//! RSS parsing, source detection, per-source extraction and description tidy (5.2-5.7), plus
//! the built-in source presets (5.1).

use crate::magnet::{build_magnet, extract_info_hash, normalize_hash};
use crate::model::{
    FeedSource, RawFeed, RawItem, RssCategory, RssEnclosure, RssGuid, SourceKind, TorrentItem,
};
use crate::util::{
    between, decode_entities, format_rfc3339, is_safe_link, parse_rfc822, parse_size, sha1_hex,
    url_encode,
};
use crate::xml;
use serde_json::Value;
use std::collections::HashSet;

/// Maximum items kept from one feed.
pub const MAX_ITEMS: usize = 2000;
/// Maximum response body.
pub const MAX_BODY: usize = 10 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FeedError {
    #[error("Invalid RSS feed")]
    NotRss,
    #[error("Did not return a valid RSS feed")]
    HtmlResponse,
    #[error("Invalid JSON results")]
    NotJson,
}

/// The RSS 2.0 feed of animetosho.net, which took over from animetosho.org: that one stopped
/// getting releases in May 2026 and later answered `403 Feed disabled` (#453).
pub const ANIMETOSHO_FEED: &str = "https://feed.animetosho.net/rss2";

/// The same as JSON. It also says how many seed a torrent and where its `.torrent` is, which the
/// RSS does not.
pub const ANIMETOSHO_JSON: &str = "https://feed.animetosho.net/json";

/// NekoBT's Torznab feed: the newest releases, or a search with `&q=`. 100 items is the most
/// it returns (`t=caps`).
pub const NEKOBT_FEED: &str = "https://nekobt.to/api/torznab/api?t=search&limit=100";

/// Presets that ship disabled: left out of the Torrents page source dropdown unless they are
/// the current Discovery source, but still selectable in Settings > Torrents and
/// searchable from Find torrents. AniDex answered 502 on 2026-10-14 (#5).
pub const DISABLED_PRESETS: &[&str] = &["anidex"];

/// Preset table (U-1, maintained in one place). Checked live by `tests/feeds_alive.rs`.
pub fn builtin_sources() -> Vec<FeedSource> {
    let s = |id: &str, name: &str, kind, latest: &str, search: Option<&str>, pos| FeedSource {
        id: id.into(),
        name: name.into(),
        kind: Some(kind),
        latest_url: latest.into(),
        search_url: search.map(Into::into),
        enabled: !DISABLED_PRESETS.contains(&id),
        builtin: true,
        position: pos,
    };
    vec![
        s(
            "nyaa",
            "Nyaa",
            SourceKind::NyaaSi,
            "https://nyaa.si/?page=rss&c=1_2&f=0",
            Some("https://nyaa.si/?page=rss&c=1_2&f=0&q=%title%"),
            0,
        ),
        s(
            "nekobt",
            "NekoBT",
            SourceKind::NekoBt,
            NEKOBT_FEED,
            Some(&format!("{NEKOBT_FEED}&q=%title%")),
            1,
        ),
        s(
            "animetosho",
            "AnimeTosho",
            SourceKind::AnimeTosho,
            ANIMETOSHO_JSON,
            Some(&format!("{ANIMETOSHO_JSON}?q=%title%")),
            2,
        ),
        s(
            "subsplease",
            "SubsPlease (1080p)",
            SourceKind::SubsPlease,
            "https://subsplease.org/rss/?t&r=1080",
            None,
            3,
        ),
        s(
            "tokyotosho",
            "TokyoTosho",
            SourceKind::TokyoTosho,
            "https://www.tokyotosho.info/rss.php?filter=1,11&zwnj=0",
            Some(
                "https://www.tokyotosho.info/rss.php?filter=1,11&zwnj=0&terms=%title%&searchName=true",
            ),
            4,
        ),
        s(
            "anidex",
            "AniDex",
            SourceKind::AniDex,
            "https://anidex.info/rss/?cat=1&lang_id=1",
            Some("https://anidex.info/rss/?cat=1&lang_id=1&q=%title%"),
            5,
        ),
    ]
}

/// Rewrite feed URLs on hosts that moved, so sources saved before the move keep working.
pub fn upgrade_feed_url(url: &str) -> String {
    const OLD_ANIMETOSHO: [&str; 2] =
        ["://feed.animetosho.org/rss2", "://animetosho.org/feed/rss2"];
    for old in OLD_ANIMETOSHO {
        if let Some(i) = url.find(old) {
            let query = url[i + old.len()..].replace("only_tor=1", "magnet_only=1");
            return format!("{ANIMETOSHO_FEED}{query}");
        }
    }
    url.to_string()
}

/// [`upgrade_feed_url`] for a source that ships with Seiton: AnimeTosho's was saved as RSS.
pub fn upgrade_builtin_url(url: &str) -> String {
    let url = upgrade_feed_url(url);
    let Some(query) = url.strip_prefix(ANIMETOSHO_FEED) else {
        return url;
    };
    let kept: Vec<&str> = query
        .trim_start_matches('?')
        .split('&')
        .filter(|p| !p.is_empty() && !p.starts_with("magnet_only=") && !p.starts_with("only_tor="))
        .collect();
    if kept.is_empty() {
        return ANIMETOSHO_JSON.into();
    }
    format!("{ANIMETOSHO_JSON}?{}", kept.join("&"))
}

/// Extra SubsPlease resolution presets for "Search on" (11.1).
pub const SUBSPLEASE_PRESETS: &[(&str, &str)] = &[
    ("SubsPlease (1080p)", "https://subsplease.org/rss/?t&r=1080"),
    ("SubsPlease (720p)", "https://subsplease.org/rss/?t&r=720"),
    ("SubsPlease (480p)", "https://subsplease.org/rss/?t&r=480"),
    ("SubsPlease (all)", "https://subsplease.org/rss/?t&r=all"),
];

/// Taiga `GetFeedSource` (5.2): first host substring match.
pub fn detect_source(link: &str) -> SourceKind {
    let host = crate::util::url_host(link);
    if host.contains("anidex") {
        SourceKind::AniDex
    } else if host.contains("animetosho") {
        SourceKind::AnimeTosho
    } else if host.contains("nyaa.si") {
        SourceKind::NyaaSi
    } else if host.contains("nekobt") {
        SourceKind::NekoBt
    } else if host.contains("subsplease") {
        SourceKind::SubsPlease
    } else if host.contains("tokyotosho") {
        SourceKind::TokyoTosho
    } else {
        SourceKind::Generic
    }
}

/// Whether a body looks like an HTML page rather than XML.
pub fn looks_like_html(body: &str) -> bool {
    let t = body.trim_start_matches('\u{feff}').trim_start();
    let l: String = t.chars().take(20).collect::<String>().to_ascii_lowercase();
    l.starts_with("<!doctype html") || l.starts_with("<html")
}

/// Parse an RSS 2.0 document (5.3). Entities in title/description get a second decoding pass.
pub fn parse_rss(body: &str) -> Result<RawFeed, FeedError> {
    if looks_like_html(body) {
        return Err(FeedError::HtmlResponse);
    }
    let doc = xml::parse(body);
    let rss = doc.child("rss").ok_or(FeedError::NotRss)?;
    let ch = rss.child("channel").ok_or(FeedError::NotRss)?;
    let mut feed = RawFeed {
        title: ch.child_text("title"),
        link: ch.child_text("link"),
        description: ch.child_text("description"),
        items: Vec::new(),
    };
    for it in ch.children_named("item") {
        let mut item = RawItem {
            title: decode_entities(&it.child_text("title"), true),
            link: it.child_text("link"),
            description: decode_entities(&it.child_text("description"), true),
            author: it.child_text("author"),
            comments: it.child_text("comments"),
            pub_date: it.child_text("pubDate"),
            ..Default::default()
        };
        if item.title.is_empty() && item.description.is_empty() {
            continue;
        }
        if let Some(c) = it.child("category") {
            item.category = Some(RssCategory {
                domain: c.attr("domain").unwrap_or_default().to_string(),
                value: c.text.trim().to_string(),
            });
        }
        if let Some(e) = it.child("enclosure") {
            item.enclosure = Some(RssEnclosure {
                url: e.attr("url").unwrap_or_default().to_string(),
                length: e.attr("length").unwrap_or_default().to_string(),
                mime: e.attr("type").unwrap_or_default().to_string(),
            });
        }
        if let Some(g) = it.child("guid") {
            let perma = g.attr("isPermaLink").map(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "true" | "1" | "yes" | "on"
                )
            });
            item.guid = Some(RssGuid {
                value: g.text.trim().to_string(),
                is_permalink: perma.unwrap_or(true),
            });
        }
        for c in &it.children {
            if c.name.contains(':') {
                item.ns.insert(c.name.clone(), c.text.trim().to_string());
            }
        }
        feed.items.push(item);
        if feed.items.len() >= MAX_ITEMS {
            break;
        }
    }
    Ok(feed)
}

fn parse_magnet_link(item: &RawItem) -> Option<String> {
    if let Some(e) = &item.enclosure
        && e.url.starts_with("magnet:")
    {
        return Some(e.url.clone());
    }
    let m = between(&item.description, "<a href=\"magnet:?", "\"");
    (!m.is_empty()).then(|| format!("magnet:?{m}"))
}

fn ns_u32(item: &RawItem, key: &str) -> Option<u32> {
    item.ns.get(key).and_then(|v| v.trim().parse().ok())
}

/// Size after `label` in a description, up to the next tag, `|` or line break, or the end
/// (AnimeTosho's `only_tor=1` description ends right after the size, #5).
fn size_after(description: &str, label: &str) -> u64 {
    let after = between(description, label, "");
    let end = after.find(['|', '<', '\n']).unwrap_or(after.len());
    parse_size(&after[..end])
}

/// Split a NekoBT title into the release name and the languages in its tags:
/// `Name {Tags:L0;V9;C1;A=ja;F=en;S=en,de;}`, where `A` is audio, `F` fansubs and `S` official
/// subtitles. No tags: `None`.
fn split_nekobt_tags(title: &str) -> (&str, Option<Vec<&str>>) {
    let Some((name, tags)) = title.rsplit_once("{Tags:") else {
        return (title, None);
    };
    let languages = tags
        .trim_end()
        .trim_end_matches('}')
        .split(';')
        .filter_map(|t| t.split_once('='))
        .filter(|(k, _)| matches!(*k, "A" | "F" | "S"))
        .flat_map(|(_, v)| v.split(','))
        .collect();
    (name.trim_end(), Some(languages))
}

/// Whether a NekoBT release has English audio or subtitles. `enm` is English subtitles with
/// honorifics. An untagged title counts, as nothing says otherwise.
fn nekobt_in_english(title: &str) -> bool {
    split_nekobt_tags(title)
        .1
        .is_none_or(|l| l.iter().any(|l| matches!(*l, "en" | "enm")))
}

/// Extract a [`TorrentItem`] from a raw item (5.4), tidy the description (5.5), derive hash,
/// magnet, date and key (5.7). `trackers` feed generated magnets (empty = defaults).
pub fn extract(
    raw: &RawItem,
    kind: SourceKind,
    source_id: &str,
    trackers: &[String],
) -> TorrentItem {
    let mut t = TorrentItem {
        source_id: source_id.to_string(),
        title: raw.title.clone(),
        link: raw.link.clone(),
        description: raw.description.clone(),
        pub_date_raw: raw.pub_date.clone(),
        guid: raw.guid.clone(),
        ..Default::default()
    };
    let guid_value = raw
        .guid
        .as_ref()
        .map(|g| g.value.clone())
        .unwrap_or_default();
    match kind {
        SourceKind::NyaaSi => {
            t.info_link = Some(guid_value.clone()).filter(|s| !s.is_empty());
            t.size = raw.ns.get("nyaa:size").map_or(0, |s| parse_size(s));
            t.seeders = ns_u32(raw, "nyaa:seeders");
            t.leechers = ns_u32(raw, "nyaa:leechers");
            t.downloads = ns_u32(raw, "nyaa:downloads");
            t.info_hash = raw.ns.get("nyaa:infoHash").and_then(|h| normalize_hash(h));
            t.feed_category = raw.ns.get("nyaa:category").cloned().unwrap_or_default();
            for k in ["nyaa:trusted", "nyaa:remake", "nyaa:categoryId"] {
                if let Some(v) = raw.ns.get(k) {
                    t.extra.insert(k.to_string(), v.clone());
                }
            }
            if let Some(h) = &t.info_hash {
                t.magnet = Some(build_magnet(h, &t.title, trackers));
            }
        }
        SourceKind::NekoBt => {
            t.title = split_nekobt_tags(&raw.title).0.to_string();
            t.info_link = Some(guid_value.clone()).filter(|s| !s.is_empty());
            if let Some(e) = &raw.enclosure {
                t.size = e.length.trim().parse().unwrap_or(0);
            }
            t.magnet = parse_magnet_link(raw);
            // The `torznab:attr` elements repeat one name, which `RawItem::ns` cannot hold; the
            // description has the same numbers.
            let count = |label| {
                let after = between(&raw.description, label, "");
                let end = after
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(after.len());
                after[..end].parse().ok()
            };
            t.seeders = count("Seeders: ");
            t.leechers = count("Leechers: ");
            t.downloads = count("Completed: ");
        }
        SourceKind::AnimeTosho => {
            if t.link.contains("/view/")
                && let Some(e) = raw.enclosure.as_ref().filter(|e| !e.url.is_empty())
            {
                t.link = e.url.clone();
            }
            t.info_link = Some(guid_value.clone()).filter(|s| !s.is_empty());
            t.size = size_after(&raw.description, "<strong>Total Size</strong>: ");
            if t.size == 0
                && let Some(e) = &raw.enclosure
            {
                // animetosho.net words the description differently and gives the exact size here.
                t.size = e.length.trim().parse().unwrap_or(0);
            }
            t.magnet = parse_magnet_link(raw);
        }
        SourceKind::SubsPlease => {
            t.size = raw.ns.get("subsplease:size").map_or(0, |s| parse_size(s));
            // The guid is the info hash (base32 in the `?t` torrent-link feed, #5), so the
            // torrent-link variant gets a hash and a magnet just like the magnet variant.
            if raw.guid.as_ref().is_some_and(|g| !g.is_permalink) {
                t.info_hash = normalize_hash(&guid_value);
            }
            if !t.link.starts_with("magnet:")
                && let Some(h) = &t.info_hash
            {
                t.magnet = Some(build_magnet(h, &t.title, trackers));
            }
            t.feed_category = raw
                .category
                .as_ref()
                .map(|c| c.value.clone())
                .unwrap_or_default();
        }
        SourceKind::TokyoTosho => {
            t.size = parse_size(between(&raw.description, "Size: ", "<"));
            t.magnet = parse_magnet_link(raw);
            t.description = between(&raw.description, "Comment: ", "").to_string();
            t.info_link = Some(guid_value.clone()).filter(|s| !s.is_empty());
            t.feed_category = raw
                .category
                .as_ref()
                .map(|c| c.value.clone())
                .unwrap_or_default();
        }
        SourceKind::AniDex => {
            t.size = parse_size(between(&raw.description, "Size: ", " |"));
            t.magnet = parse_magnet_link(raw);
            if raw.guid.as_ref().is_some_and(|g| g.is_permalink) {
                t.info_link = Some(guid_value.clone()).filter(|s| !s.is_empty());
            }
        }
        SourceKind::Generic => {
            if let Some(e) = &raw.enclosure {
                t.size = e.length.trim().parse().unwrap_or(0);
            }
            if t.size == 0 {
                // Trackers such as AniRena send `length="0"` and put "Size: 706.8 MB | ..." in
                // the description instead (#5).
                t.size = size_after(&raw.description, "Size: ");
            }
            t.magnet = parse_magnet_link(raw);
            if raw.guid.as_ref().is_some_and(|g| g.is_permalink)
                && (guid_value.starts_with("http://") || guid_value.starts_with("https://"))
            {
                t.info_link = Some(guid_value.clone());
            }
            t.feed_category = raw
                .category
                .as_ref()
                .map(|c| c.value.clone())
                .unwrap_or_default();
        }
    }
    if t.link.starts_with("magnet:") && t.magnet.is_none() {
        t.magnet = Some(t.link.clone());
    }
    if t.info_hash.is_none() {
        t.info_hash = t.magnet.as_deref().and_then(extract_info_hash);
    }
    if !is_safe_link(&t.link) {
        t.link.clear();
    }
    t.info_link = t
        .info_link
        .filter(|l| is_safe_link(l) && !l.starts_with("magnet:"));
    t.pub_date = parse_rfc822(&t.pub_date_raw);
    t.description = tidy_description(&t.description);
    t.key = item_key(&t);
    t
}

/// Taiga `TidyFeedItemDescription` + D-9.
pub fn tidy_description(s: &str) -> String {
    let mut d = s.to_string();
    for br in ["</p>", "<br/>", "<br />", "<br>", "<BR>"] {
        d = d.replace(br, "\n");
    }
    // Strip tags.
    let mut out = String::with_capacity(d.len());
    let mut in_tag = false;
    for c in d.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    let mut d = out.trim_matches(|c| c == ' ' || c == '\n').to_string();
    while d.contains("\n\n") {
        d = d.replace("\n\n", "\n");
    }
    d = d.replace('\n', " | ");
    while d.contains("  ") {
        d = d.replace("  ", " ");
    }
    d
}

/// `ItemKey` (5.7).
pub fn item_key(t: &TorrentItem) -> String {
    if let Some(h) = &t.info_hash {
        return h.clone();
    }
    let id = t
        .guid
        .as_ref()
        .map(|g| g.value.as_str())
        .filter(|v| !v.is_empty())
        .or(Some(t.link.as_str()).filter(|l| !l.is_empty()))
        .unwrap_or(&t.title);
    sha1_hex(format!("{}\n{id}", t.source_id).as_bytes())
}

/// The items in what `url` answered: RSS, or AnimeTosho's JSON.
pub fn parse_items(
    body: &str,
    source: &FeedSource,
    url: &str,
    trackers: &[String],
) -> Result<Vec<TorrentItem>, FeedError> {
    if url.starts_with(ANIMETOSHO_JSON) {
        return parse_tosho_json(body, &source.id, trackers);
    }
    Ok(extract_all(&parse_rss(body)?, source, url, trackers))
}

/// A count or time, whichever way it is written; `None` for anything else.
fn json_number(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_f64().filter(|n| *n >= 0.0).map(|n| n as u64))
        .or_else(|| v.as_str()?.trim().parse().ok())
}

/// How long a torrent is up before nobody seeding it means something: the first count is of a
/// minute after, when hardly anyone knows it.
const FIRST_SEEDERS_SECS: u64 = 3600;

/// AnimeTosho's JSON: a list of releases. A field that is missing or odd is unknown, and what has
/// no name or nothing to download is left out.
fn parse_tosho_json(
    body: &str,
    source_id: &str,
    trackers: &[String],
) -> Result<Vec<TorrentItem>, FeedError> {
    if looks_like_html(body) {
        return Err(FeedError::HtmlResponse);
    }
    let list: Vec<Value> = serde_json::from_str(body).map_err(|_| FeedError::NotJson)?;
    let mut seen = HashSet::new();
    Ok(list
        .iter()
        .take(MAX_ITEMS)
        .filter_map(|v| tosho_item(v, source_id, trackers))
        .filter(|t| seen.insert(t.key.clone()))
        .collect())
}

fn tosho_item(v: &Value, source_id: &str, trackers: &[String]) -> Option<TorrentItem> {
    let text = |key: &str| {
        let s = v[key].as_str().map(str::trim);
        s.filter(|s| !s.is_empty()).map(str::to_string)
    };
    let number = |key: &str| json_number(&v[key]).filter(|n| *n > 0);
    let title = text("title").or_else(|| text("torrent_name"))?;
    let magnet = text("magnet_uri").filter(|m| m.starts_with("magnet:"));
    let info_hash = text("info_hash")
        .and_then(|h| normalize_hash(&h))
        .or_else(|| magnet.as_deref().and_then(extract_info_hash));
    // Without a name in it a client shows the hash until it has the metadata.
    let magnet = match (magnet, &info_hash) {
        (Some(m), _) if m.contains("&dn=") || m.contains("?dn=") => Some(m),
        (Some(m), _) => Some(format!("{m}&dn={}", url_encode(&title))),
        (None, hash) => hash.as_ref().map(|h| build_magnet(h, &title, trackers)),
    };
    let link = text("torrent_url")
        .filter(|l| is_safe_link(l))
        .or_else(|| magnet.clone())?;
    let posted = number("timestamp");
    let count = |key: &str| json_number(&v[key]).and_then(|n| u32::try_from(n).ok());
    let counted =
        number("tracker_updated").is_some_and(|at| at >= posted.unwrap_or(0) + FIRST_SEEDERS_SECS);
    let mut t = TorrentItem {
        source_id: source_id.to_string(),
        title,
        link,
        info_link: text("link").filter(|l| is_safe_link(l) && !l.starts_with("magnet:")),
        magnet,
        info_hash,
        size: number("total_size").unwrap_or(0),
        // 0 says nobody has it any more, but not before anyone could.
        seeders: count("seeders").filter(|n| *n > 0 || counted),
        leechers: count("leechers").filter(|n| *n > 0 || counted),
        pub_date: posted.and_then(|n| i64::try_from(n).ok()),
        ..Default::default()
    };
    t.pub_date_raw = t.pub_date.map(format_rfc3339).unwrap_or_default();
    t.key = item_key(&t);
    Some(t)
}

/// Extract every item of a parsed feed; duplicates by key are dropped (first kept). The NekoBT
/// preset keeps the English-translated releases, as the Nyaa one does with its category; a
/// custom NekoBT feed keeps everything.
pub fn extract_all(
    feed: &RawFeed,
    source: &FeedSource,
    request_url: &str,
    trackers: &[String],
) -> Vec<TorrentItem> {
    let kind = source.kind.unwrap_or_else(|| {
        if feed.link.is_empty() {
            detect_source(request_url)
        } else {
            detect_source(&feed.link)
        }
    });
    let mut seen = HashSet::new();
    let english_only = source.builtin && kind == SourceKind::NekoBt;
    feed.items
        .iter()
        .filter(|r| !english_only || nekobt_in_english(&r.title))
        .map(|r| extract(r, kind, &source.id, trackers))
        .filter(|t| seen.insert(t.key.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: &str = "0123456789abcdef0123456789abcdef01234567";

    fn src(id: &str) -> FeedSource {
        FeedSource {
            id: id.into(),
            name: id.into(),
            kind: None,
            latest_url: String::new(),
            search_url: None,
            enabled: true,
            builtin: false,
            position: 0,
        }
    }

    fn one(xml: &str) -> TorrentItem {
        let f = parse_rss(xml).unwrap();
        let items = extract_all(&f, &src("s"), "", &[]);
        assert_eq!(items.len(), 1);
        items.into_iter().next().unwrap()
    }

    #[test]
    fn nyaa() {
        let t = one(include_str!("../tests/fixtures/nyaa.xml"));
        assert_eq!(t.info_link.as_deref(), Some("https://nyaa.si/view/1234567"));
        assert_eq!(t.link, "https://nyaa.si/download/1234567.torrent");
        assert_eq!(t.size, 1288490188);
        assert_eq!(
            (t.seeders, t.leechers, t.downloads),
            (Some(152), Some(3), Some(941))
        );
        assert_eq!(t.info_hash.as_deref(), Some(H));
        assert!(t.magnet.as_deref().unwrap().contains("&dn=%5BErai-raws%5D"));
        assert_eq!(t.feed_category, "Anime - English-translated");
        assert_eq!(t.pub_date, Some(1711730100));
        assert_eq!(t.extra.get("nyaa:trusted").map(String::as_str), Some("Yes"));
        assert_eq!(
            t.description,
            format!(
                "#1234567 | [Erai-raws] Sousou no Frieren - 12 [1080p] | 1.2 GiB | Anime - English-translated | {H}"
            )
        );
        assert_eq!(t.key, H);
    }

    #[test]
    fn animetosho() {
        let t = one(include_str!("../tests/fixtures/animetosho.xml"));
        assert_eq!(
            t.link,
            "https://animetosho.org/storage/torrent/ab/x.torrent"
        );
        assert!(t.info_link.unwrap().contains("/view/"));
        assert_eq!(t.size, 1300000000);
        assert_eq!(
            t.magnet.as_deref(),
            Some(&*format!("magnet:?xt=urn:btih:{H}&dn=x"))
        );
        assert_eq!(t.info_hash.as_deref(), Some(H));
    }

    #[test]
    fn subsplease() {
        let t = one(include_str!("../tests/fixtures/subsplease.xml"));
        assert_eq!(t.size, 1503238553);
        assert!(
            t.magnet
                .as_deref()
                .unwrap()
                .starts_with("magnet:?xt=urn:btih:")
        );
        assert_eq!(t.info_hash.as_deref(), Some(H));
        assert_eq!(t.feed_category, "1080p");
        assert!(!t.guid.as_ref().unwrap().is_permalink);
        assert_eq!(t.info_link, None);
    }

    #[test]
    fn tokyotosho() {
        let t = one(include_str!("../tests/fixtures/tokyotosho.xml"));
        assert_eq!(t.size, 12500000000);
        assert_eq!(
            t.magnet.as_deref(),
            Some(&*format!("magnet:?xt=urn:btih:{H}"))
        );
        assert_eq!(t.description, "Batch of season 1");
        assert!(t.info_link.unwrap().contains("details.php"));
    }

    #[test]
    fn anidex() {
        let t = one(include_str!("../tests/fixtures/anidex.xml"));
        assert_eq!(t.size, 13421772800);
        assert_eq!(
            t.info_link.as_deref(),
            Some("https://anidex.info/torrent/123456")
        );
    }

    #[test]
    fn generic() {
        let t = one(include_str!("../tests/fixtures/generic.xml"));
        assert_eq!(t.size, 734003200);
        assert_eq!(t.seeders, None);
    }

    /// Every item of a feed, with the source detected from the channel link.
    fn all(xml: &str) -> Vec<TorrentItem> {
        extract_all(&parse_rss(xml).unwrap(), &src("s"), "", &[])
    }

    // Captured from the live presets on 2026-10-14 (#5), trimmed to two items each.

    #[test]
    fn live_nyaa() {
        let items = all(include_str!("../tests/fixtures/live/nyaa.xml"));
        assert_eq!(items.len(), 2);
        let t = &items[0];
        assert_eq!(t.link, "https://nyaa.si/download/2173780.torrent");
        assert_eq!(t.info_link.as_deref(), Some("https://nyaa.si/view/2173780"));
        assert_eq!(t.size, 2254857830);
        assert_eq!(
            (t.seeders, t.leechers, t.downloads),
            (Some(5), Some(7), Some(7))
        );
        let h = "f2de262be50159ace8c890f72344589739be4438";
        assert_eq!(t.info_hash.as_deref(), Some(h));
        assert!(
            t.magnet
                .as_deref()
                .unwrap()
                .starts_with(&format!("magnet:?xt=urn:btih:{h}&dn=Fate"))
        );
        assert_eq!(t.feed_category, "Anime - English-translated");
        assert_eq!(t.extra.get("nyaa:trusted").map(String::as_str), Some("No"));
        assert_eq!(t.pub_date, Some(1791964400));
        assert_eq!(t.key, h);
    }

    /// The `only_tor=1` feed: no magnet or hash, the enclosure is the Nyaa `.torrent`.
    #[test]
    fn live_animetosho() {
        let items = all(include_str!("../tests/fixtures/live/animetosho.xml"));
        assert_eq!(items.len(), 2);
        let t = &items[0];
        assert!(
            t.title
                .starts_with("Lupin III - The Legend of the Gold of Babylon")
        );
        assert_eq!(t.link, "http://nyaa.si/download/2107640.torrent");
        assert_eq!(
            t.info_link.as_deref(),
            Some("https://animetosho.org/view/a764689")
        );
        assert_eq!(t.size, 7153000000);
        assert_eq!((t.magnet.as_deref(), t.info_hash.as_deref()), (None, None));
        assert_eq!(t.pub_date, Some(1778284861));
        assert_eq!(items[1].size, 1044000000);
    }

    /// animetosho.net, captured on 2026-12-27.
    #[test]
    fn live_animetosho_net() {
        let items = all(include_str!("../tests/fixtures/live/animetosho_net.xml"));
        assert_eq!(items.len(), 1);
        let t = &items[0];
        assert!(t.title.starts_with("[BlackRabbit] Frieren"));
        assert_eq!(
            t.info_link.as_deref(),
            Some("https://animetosho.net/view/687355")
        );
        assert_eq!(t.size, 8423228390);
        assert!(t.link.starts_with("magnet:"));
        let h = "05bd3a45348e1338117e89cf1e25fd76b7a30de3";
        assert_eq!(t.info_hash.as_deref(), Some(h));
    }

    /// The `?t` feed links to the `.torrent`; the base32 guid gives hash and magnet.
    /// Real answers, captured on 2026-12-28.
    #[test]
    fn live_animetosho_json() {
        let source = src("animetosho");
        let url = "https://feed.animetosho.net/json?q=x";
        let parse = |body: &str| parse_items(body, &source, url, &[]);
        let items = parse(include_str!("../tests/fixtures/live/animetosho.json")).unwrap();
        assert_eq!(items.len(), 5);
        // A minute old: nobody seeding says nothing yet, somebody getting it does.
        let new = &items[0];
        assert!(new.title.starts_with("Black Clover S02E13"));
        assert_eq!((new.seeders, new.leechers), (None, Some(2)));
        assert_eq!(new.pub_date, Some(1798457549));
        let t = &items[1];
        assert_eq!(t.key, "acb22a0649b8b9aaea3237f51012b2a3aa73b9ce");
        assert_eq!(t.info_hash.as_ref(), Some(&t.key));
        assert!(
            t.link.starts_with("https://storage.animetosho.net/") && t.link.contains(".torrent")
        );
        assert_eq!(
            t.info_link.as_deref(),
            Some("https://animetosho.net/view/576431")
        );
        assert_eq!((t.seeders, t.leechers), (Some(31), Some(0)));
        assert_eq!(t.size, 206419296);
        // The magnet gets the name it does not have.
        let magnet = t.magnet.as_deref().unwrap();
        assert_eq!(extract_info_hash(magnet).as_ref(), Some(&t.key));
        assert!(magnet.ends_with("&dn=%5BASW%5D%20Spy%20x%20Family%20-%2042%20%5B1080p%20HEVC%20x265%2010Bit%5D%5BAAC%5D"), "{magnet}");
        // Counted years after it came out: nobody has it.
        assert_eq!(items[3].seeders, Some(0));
        // No `.torrent` on the site.
        assert_eq!(Some(&items[4].link), items[4].magnet.as_ref());

        assert_eq!(parse("[]").unwrap(), []);
        assert_eq!(parse("<!DOCTYPE html><html>"), Err(FeedError::HtmlResponse));
        for bad in ["", "{\"error\": \"x\"}", "<rss/>"] {
            assert_eq!(parse(bad), Err(FeedError::NotJson), "{bad}");
        }
    }

    /// One odd release does not take the list with it.
    #[test]
    fn odd_values_in_json_are_unknown() {
        let body = format!(
            r#"[null, 5, "x", {{}}, {{"title": null, "info_hash": "{H}"}}, {{"title": "nothing to get"}},
            {{"title": "A", "info_hash": "{H}", "seeders": "7", "leechers": -1, "total_size": 12.0,
              "timestamp": "soon", "torrent_url": "javascript:alert(1)", "link": 5}},
            {{"title": "A again", "info_hash": "{H}"}},
            {{"title": null, "torrent_name": "B", "torrent_url": "https://x/b.torrent",
              "info_hash": "zz", "magnet_uri": null, "seeders": null, "tracker_updated": null}},
            {{"title": "C", "torrent_url": "https://x/c.torrent", "seeders": 0, "timestamp": 1000000,
              "tracker_updated": 999999}},
            {{"title": "D", "torrent_url": "https://x/d.torrent", "seeders": 0,
              "tracker_updated": 0}}]"#
        );
        let items = parse_items(&body, &src("s"), ANIMETOSHO_JSON, &[]).unwrap();
        let of = |t: &TorrentItem| (t.title.clone(), t.seeders, t.leechers, t.size, t.pub_date);
        assert_eq!(
            items.iter().map(of).collect::<Vec<_>>(),
            [
                ("A".into(), Some(7), None, 12, None),
                ("B".into(), None, None, 0, None),
                ("C".into(), None, None, 0, Some(1000000)),
                ("D".into(), None, None, 0, None),
            ]
        );
        assert!(items[0].link.starts_with("magnet:") && items[0].info_link.is_none());
        assert_eq!(
            (items[1].link.as_str(), &items[1].magnet),
            ("https://x/b.torrent", &None)
        );
    }

    #[test]
    fn live_subsplease() {
        let items = all(include_str!("../tests/fixtures/live/subsplease.xml"));
        assert_eq!(items.len(), 2);
        let t = &items[0];
        assert_eq!(t.link, "https://nyaa.si/view/2173708/torrent");
        assert_eq!(t.size, 31471372861);
        let h = "a8e863c7ef94b40756cb0ab5690949b9262fcd79";
        assert_eq!(t.info_hash.as_deref(), Some(h));
        assert!(
            t.magnet
                .as_deref()
                .unwrap()
                .starts_with(&format!("magnet:?xt=urn:btih:{h}&dn="))
        );
        assert_eq!(t.feed_category, "Mairimashita! Iruma-kun S3 - 1080");
        assert_eq!(t.info_link, None);
        assert_eq!(t.pub_date, Some(1791900729));
        assert_eq!(t.key, h);
        assert_eq!(
            items[1].info_hash.as_deref(),
            Some("7776e86fe85f6a9a9901cd2d1156ee5d70eb0c7b")
        );
    }

    #[test]
    fn live_tokyotosho() {
        let items = all(include_str!("../tests/fixtures/live/tokyotosho.xml"));
        assert_eq!(items.len(), 2);
        let t = &items[0];
        assert_eq!(t.link, "https://nyaa.si/download/2173716.torrent");
        assert_eq!(
            t.info_link.as_deref(),
            Some("https://www.tokyotosho.info/details.php?id=2124893")
        );
        assert_eq!(t.size, 644560000);
        assert!(
            t.magnet
                .as_deref()
                .unwrap()
                .starts_with("magnet:?xt=urn:btih:5JE36VOB")
        );
        assert_eq!(
            t.info_hash.as_deref(),
            Some("ea49bf55c1c8b0c3f7f44be034b949d36840499b")
        );
        assert_eq!(t.description, "Erai release missed by TT");
        assert_eq!(t.feed_category, "Anime");
        assert_eq!(t.pub_date, Some(1791951320));
    }

    /// A generic RSS feed (AniRena): size only in the description, `length="0"`.
    #[test]
    fn live_generic() {
        let f = parse_rss(include_str!("../tests/fixtures/live/anirena.xml")).unwrap();
        assert_eq!(detect_source(&f.link), SourceKind::Generic);
        let items = extract_all(&f, &src("s"), "", &[]);
        assert_eq!(items.len(), 2);
        let t = &items[0];
        let page = "https://www.anirena.com/torrents/01a13976-13e1-7255-a06b-487cfcc9c588";
        assert_eq!(t.link, page);
        assert_eq!(t.info_link.as_deref(), Some(page));
        assert_eq!(t.size, 706800000);
        assert_eq!(t.pub_date, Some(1791965400));
        assert_eq!(items[1].size, 478900000);
        // An explicit enclosure length still wins over the description.
        assert_eq!(
            one(include_str!("../tests/fixtures/generic.xml")).size,
            734003200
        );
    }

    /// Captured on 2026-12-27, trimmed to three items: English, French only, English.
    #[test]
    fn live_nekobt() {
        let feed = parse_rss(include_str!("../tests/fixtures/live/nekobt.xml")).unwrap();
        // The channel has no link: the kind comes from the request.
        let mut source = src("nekobt");
        let all = extract_all(&feed, &source, NEKOBT_FEED, &[]);
        assert_eq!(all.len(), 3);
        let t = &all[0];
        assert_eq!(
            t.title,
            "[Ironclad] Frieren: Beyond Journey's End - S02 (BD 1080p AV1) | Sousou no Frieren \
             (Multi-Audio, Multi-Subs)"
        );
        assert_eq!(
            t.info_link.as_deref(),
            Some("https://nekobt.to/torrents/13161015825677")
        );
        assert_eq!(t.size, 6107202578);
        assert_eq!(
            (t.seeders, t.leechers, t.downloads),
            (Some(40), Some(0), Some(1445))
        );
        let h = "07a748304e430ed0367e293cab7c3f0d8d89175e";
        assert_eq!(t.info_hash.as_deref(), Some(h));
        assert!(t.magnet.as_deref().unwrap().contains("&tr=https%3A%2F%2F"));
        assert!(all[1].title.contains("Tsundere-Raws"));

        source.builtin = true;
        let english = extract_all(&feed, &source, NEKOBT_FEED, &[]);
        assert_eq!(english.len(), 2);
        assert!(english.iter().all(|t| !t.title.contains("Tsundere-Raws")));
    }

    #[test]
    fn nekobt_tags() {
        assert_eq!(split_nekobt_tags("Show - 01"), ("Show - 01", None));
        assert!(nekobt_in_english("Show - 01"));
        assert!(nekobt_in_english("Show {Tags:L3;A=ja;F=enm;}"));
        assert!(nekobt_in_english("Show {Tags:V9;C1;A=ja,en;S=de;}"));
        assert!(!nekobt_in_english("Show {Tags:L0;V9;C1;A=ja;S=frfr;}"));
        assert!(!nekobt_in_english("Show {Tags:V9;C1;A=ja;}"));
    }

    #[test]
    fn presets() {
        let p = builtin_sources();
        let enabled: Vec<_> = p
            .iter()
            .filter(|s| s.enabled)
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(
            enabled,
            ["nyaa", "nekobt", "animetosho", "subsplease", "tokyotosho"]
        );
        let at = p.iter().find(|s| s.id == "animetosho").unwrap();
        assert!(at.latest_url.starts_with(ANIMETOSHO_JSON));
        assert_eq!(
            crate::search::search_url(at.search_url.as_deref().unwrap(), "a b"),
            crate::search::animetosho_url("a b")
        );
        let neko = p.iter().find(|s| s.id == "nekobt").unwrap();
        assert_eq!(
            crate::search::search_url(neko.search_url.as_deref().unwrap(), "a b"),
            crate::search::nekobt_url("a b")
        );
        assert!(p.iter().all(|s| !s.latest_url.contains("animetosho.org")));
    }

    #[test]
    fn moved_hosts() {
        assert_eq!(
            upgrade_feed_url("https://feed.animetosho.org/rss2?only_tor=1&q=%title%"),
            "https://feed.animetosho.net/rss2?magnet_only=1&q=%title%"
        );
        assert_eq!(
            upgrade_feed_url("https://animetosho.org/feed/rss2?only_tor=1"),
            "https://feed.animetosho.net/rss2?magnet_only=1"
        );
        assert_eq!(
            upgrade_feed_url("http://feed.animetosho.org/rss2"),
            "https://feed.animetosho.net/rss2"
        );
        // The built-in source goes on as JSON, wherever it was saved.
        for (saved, now) in [
            (
                "https://feed.animetosho.org/rss2?only_tor=1",
                ANIMETOSHO_JSON,
            ),
            (
                "https://feed.animetosho.net/rss2?magnet_only=1",
                ANIMETOSHO_JSON,
            ),
            (
                "https://feed.animetosho.net/rss2?magnet_only=1&q=%title%",
                "https://feed.animetosho.net/json?q=%title%",
            ),
            (ANIMETOSHO_JSON, ANIMETOSHO_JSON),
            ("https://nyaa.si/?page=rss", "https://nyaa.si/?page=rss"),
        ] {
            assert_eq!(upgrade_builtin_url(saved), now);
        }
        let nyaa = "https://nyaa.si/?page=rss&c=1_2&f=0";
        assert_eq!(upgrade_feed_url(nyaa), nyaa);
    }

    #[test]
    fn rss_edge_cases() {
        assert_eq!(
            parse_rss("<!DOCTYPE html><html></html>"),
            Err(FeedError::HtmlResponse)
        );
        assert_eq!(parse_rss("<feed></feed>"), Err(FeedError::NotRss));
        let f = parse_rss("<rss><channel><link>https://x.org/</link></channel></rss>").unwrap();
        assert!(f.items.is_empty());
        let f = parse_rss(
            "<rss><channel><item><description>only desc</description><guid>g</guid></item><item><link>x</link></item><item><title>a</title><x:y>1</x:y><x:y>2</x:y></item></channel></rss>",
        )
        .unwrap();
        assert_eq!(f.items.len(), 2);
        assert!(f.items[0].guid.as_ref().unwrap().is_permalink);
        assert_eq!(f.items[1].ns.get("x:y").map(String::as_str), Some("2"));
        let many: String = (0..2001)
            .map(|i| format!("<item><title>t{i}</title></item>"))
            .collect();
        let f = parse_rss(&format!("<rss><channel>{many}</channel></rss>")).unwrap();
        assert_eq!(f.items.len(), MAX_ITEMS);
        let dup = parse_rss(
            "<rss><channel><item><title>a</title><link>https://x/1</link></item><item><title>a</title><link>https://x/1</link></item></channel></rss>",
        )
        .unwrap();
        assert_eq!(extract_all(&dup, &src("s"), "", &[]).len(), 1);
    }

    #[test]
    fn tidy() {
        assert_eq!(tidy_description("<p>a</p><p>b</p>"), "a | b");
        assert_eq!(tidy_description("a<br/>\n\nb<br />c"), "a | b | c");
        assert_eq!(tidy_description("a   b<br>c"), "a b | c");
    }

    #[test]
    fn detection() {
        assert_eq!(detect_source("https://nyaa.si/"), SourceKind::NyaaSi);
        assert_eq!(
            detect_source("https://feed.animetosho.org/rss2"),
            SourceKind::AnimeTosho
        );
        assert_eq!(
            detect_source("https://nyaa.pantsu.cat/"),
            SourceKind::Generic
        );
    }
}
