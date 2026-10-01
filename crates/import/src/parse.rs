//! Pure parsers for Taiga's files. Errors are plain strings; the caller names the file.

use std::path::PathBuf;

use roxmltree::{Document, Node, ParsingOptions};
use seiton_core::{Anime, AnimeId, FuzzyDate, ListStatus, TitleLanguage, Titles};
use seiton_store::settings::ProxyKind;

type Result<T> = std::result::Result<T, String>;

/// One entry of `anime.xml` (v1 `library::ListEntry`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaigaEntry {
    pub anime_id: AnimeId,
    pub status: ListStatus,
    pub progress: u32,
    /// 0-100 (Taiga's internal scale is AniList's POINT_100).
    pub score: u8,
    pub repeat: u32,
    pub started_at: FuzzyDate,
    pub completed_at: FuzzyDate,
    pub notes: String,
    pub private: bool,
    /// Unix seconds.
    pub last_updated: i64,
}

/// A watched episode from `history.xml <items>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaigaHistoryItem {
    pub anime_id: AnimeId,
    pub episode: u32,
    pub time: i64,
}

/// An unsent change from `history.xml <queue>`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaigaQueueItem {
    pub anime_id: AnimeId,
    pub time: i64,
    pub delete: bool,
    pub episode: Option<u32>,
    pub score: Option<u8>,
    pub status: Option<ListStatus>,
    pub rewatching: Option<bool>,
    pub repeat: Option<u32>,
    pub notes: Option<String>,
    pub started_at: Option<FuzzyDate>,
    pub completed_at: Option<FuzzyDate>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaigaHistory {
    pub items: Vec<TaigaHistoryItem>,
    pub queue: Vec<TaigaQueueItem>,
}

/// Per-anime folder and synonyms (`settings.xml <anime><items>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaigaAnimeSettings {
    pub anime_id: AnimeId,
    pub folder: String,
    pub synonyms: Vec<String>,
}

/// Settings that map onto Seiton's. `None` = not present in the source.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaigaSettings {
    /// `anilist` unless Taiga used another service (then per-anime ids are not AniList ids).
    pub active_service: Option<String>,
    pub anilist_username: Option<String>,
    pub library_folders: Vec<PathBuf>,
    pub anime: Vec<TaigaAnimeSettings>,
    pub title_language: Option<TitleLanguage>,
    pub autostart: Option<bool>,
    pub close_to_tray: Option<bool>,
    pub minimize_to_tray: Option<bool>,
    pub start_minimized: Option<bool>,
    pub check_updates: Option<bool>,
    pub scan_library: Option<bool>,
    pub sync_enabled: Option<bool>,
    pub detection_enabled: Option<bool>,
    pub poll_interval_secs: Option<u32>,
    pub update_delay_secs: Option<u32>,
    pub wait_for_close: Option<bool>,
    pub ask_confirmation: Option<bool>,
    pub ignore_outside_library: Option<bool>,
    /// (kind, host, port, username, password)
    pub proxy: Option<(ProxyKind, String, u16, String, String)>,
}

// ---- helpers ------------------------------------------------------------------------------

/// v1 list/history files are two top-level elements (`<meta>` + root): drop the meta element
/// so the rest is a well-formed document. Also drop character references XML 1.0 forbids.
fn clean(xml: &str) -> String {
    let mut s = xml.to_owned();
    if let (Some(a), Some(b)) = (s.find("<meta>"), s.find("</meta>"))
        && a < b
    {
        // Only a top-level meta (before the first other element) is in the way.
        let before = &s[..a];
        let top_level = !before
            .split('<')
            .skip(1)
            .any(|t| !t.starts_with('?') && !t.starts_with('!'));
        if top_level {
            s.replace_range(a..b + "</meta>".len(), "");
        }
    }
    remove_invalid_char_refs(&s)
}

fn remove_invalid_char_refs(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("&#") {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let end = tail.find(';').filter(|&e| e <= 12);
        let code = end.and_then(|e| {
            let body = &tail[2..e];
            match body.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok(),
                None => body.parse().ok(),
            }
        });
        match (end, code) {
            (Some(e), Some(c)) if c <= 0x1F && c != 0x9 && c != 0xA && c != 0xD => {
                rest = &tail[e + 1..];
            }
            _ => {
                out.push_str("&#");
                rest = &tail[2..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn document(text: &str) -> Result<Document<'_>> {
    Document::parse_with_options(
        text,
        ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())
}

fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|n| n.has_tag_name(name))
}

fn text_of(node: Node<'_, '_>, name: &str) -> Option<String> {
    child(node, name).map(|n| {
        n.children()
            .filter_map(|c| c.text())
            .collect::<String>()
            .trim()
            .to_owned()
    })
}

fn int_of<T: std::str::FromStr>(node: Node<'_, '_>, name: &str) -> Option<T> {
    text_of(node, name).and_then(|t| t.parse().ok())
}

fn flag(s: &str) -> bool {
    matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes")
}

/// v1 `anime::MyStatus` (NotInList, Watching, Completed, OnHold, Dropped, PlanToWatch).
pub fn status_from_v1(n: i64, rewatching: bool) -> Option<ListStatus> {
    Some(match n {
        1 if rewatching => ListStatus::Repeating,
        1 => ListStatus::Current,
        2 => ListStatus::Completed,
        3 => ListStatus::Paused,
        4 => ListStatus::Dropped,
        5 => ListStatus::Planning,
        _ => return None,
    })
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `yyyy-MM-dd HH:mm:ss` in local time (offset east of UTC) -> unix seconds.
pub fn parse_local_time(s: &str, utc_offset_secs: i32) -> Option<i64> {
    let s = s.trim();
    let (date, time) = s.split_once(' ').unwrap_or((s, "00:00:00"));
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, mo, da) = (d.next()??, d.next()??, d.next()??);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&da) {
        return None;
    }
    let mut t = time.split(':').map(|p| p.parse::<i64>().ok());
    let (h, mi, se) = (
        t.next()??,
        t.next().flatten().unwrap_or(0),
        t.next().flatten().unwrap_or(0),
    );
    Some(days_from_civil(y, mo, da) * 86_400 + h * 3600 + mi * 60 + se - i64::from(utc_offset_secs))
}

// ---- anime.xml ----------------------------------------------------------------------------

/// `user/<name>@anilist/anime.xml`. Entries with an unknown status or id are skipped.
pub fn parse_list(xml: &str) -> Result<Vec<TaigaEntry>> {
    let text = clean(xml);
    let doc = document(&text)?;
    let root = doc.root_element();
    if !root.has_tag_name("library") {
        return Err("not an anime list (no <library>)".into());
    }
    let mut out = Vec::new();
    for a in root.children().filter(|n| n.has_tag_name("anime")) {
        let Some(id) = int_of::<u32>(a, "id").filter(|&i| i > 0) else {
            continue;
        };
        let rewatching = text_of(a, "rewatching").is_some_and(|s| flag(&s));
        let Some(status) = int_of::<i64>(a, "status").and_then(|s| status_from_v1(s, rewatching))
        else {
            continue;
        };
        let mut progress = int_of(a, "progress").unwrap_or(0);
        let rewatching_ep: u32 = int_of(a, "rewatching_ep").unwrap_or(0);
        if status == ListStatus::Repeating && rewatching_ep > 0 {
            progress = rewatching_ep;
        }
        let date = |n: &str| text_of(a, n).map_or(FuzzyDate::EMPTY, |s| FuzzyDate::parse(&s));
        out.push(TaigaEntry {
            anime_id: AnimeId(id),
            status,
            progress,
            score: int_of::<u32>(a, "score").unwrap_or(0).min(100) as u8,
            repeat: int_of(a, "rewatched_times").unwrap_or(0),
            started_at: date("date_start"),
            completed_at: date("date_end"),
            notes: text_of(a, "notes").unwrap_or_default(),
            private: text_of(a, "private").is_some_and(|s| flag(&s)),
            last_updated: int_of(a, "last_updated").unwrap_or(0),
        });
    }
    Ok(out)
}

// ---- history.xml --------------------------------------------------------------------------

/// `user/<name>@anilist/history.xml`: the watch log and the unsent queue.
pub fn parse_history(xml: &str, utc_offset_secs: i32) -> Result<TaigaHistory> {
    let text = clean(xml);
    let doc = document(&text)?;
    let root = doc.root_element();
    if !root.has_tag_name("history") {
        return Err("not a history file (no <history>)".into());
    }
    let mut h = TaigaHistory::default();
    let attr_u32 = |n: Node<'_, '_>, k: &str| n.attribute(k).and_then(|v| v.trim().parse().ok());
    let time = |n: Node<'_, '_>| {
        n.attribute("time")
            .and_then(|t| parse_local_time(t, utc_offset_secs))
            .unwrap_or(0)
    };
    if let Some(items) = child(root, "items") {
        for i in items.children().filter(|n| n.has_tag_name("item")) {
            let (Some(id), Some(ep)) = (attr_u32(i, "anime_id"), attr_u32(i, "episode")) else {
                continue;
            };
            if id > 0 {
                h.items.push(TaigaHistoryItem {
                    anime_id: AnimeId(id),
                    episode: ep,
                    time: time(i),
                });
            }
        }
    }
    if let Some(queue) = child(root, "queue") {
        for i in queue.children().filter(|n| n.has_tag_name("item")) {
            let Some(id) = attr_u32(i, "anime_id").filter(|&id| id > 0) else {
                continue;
            };
            if i.attribute("enabled").is_some_and(|e| !flag(e)) {
                continue;
            }
            let rewatching = i.attribute("enable_rewatching").map(flag);
            h.queue.push(TaigaQueueItem {
                anime_id: AnimeId(id),
                time: time(i),
                delete: i.attribute("mode") == Some("delete"),
                episode: attr_u32(i, "episode"),
                score: attr_u32(i, "score").map(|s| s.min(100) as u8),
                status: i
                    .attribute("status")
                    .and_then(|s| s.trim().parse().ok())
                    .and_then(|s| status_from_v1(s, rewatching.unwrap_or(false))),
                rewatching,
                repeat: attr_u32(i, "rewatched_times"),
                notes: i.attribute("notes").map(str::to_owned),
                started_at: i.attribute("date_start").map(FuzzyDate::parse),
                completed_at: i.attribute("date_finish").map(FuzzyDate::parse),
            });
        }
    }
    Ok(h)
}

// ---- settings.xml -------------------------------------------------------------------------

fn title_language(s: &str) -> TitleLanguage {
    match s.trim().to_ascii_lowercase().as_str() {
        "english" => TitleLanguage::English,
        "native" | "japanese" => TitleLanguage::Native,
        _ => TitleLanguage::Romaji,
    }
}

/// `host`, `host:port` or `scheme://user@host:port` -> (kind, host, port).
fn parse_proxy(raw: &str) -> Option<(ProxyKind, String, u16)> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let (scheme, rest) = raw.split_once("://").unwrap_or(("http", raw));
    let kind = if scheme.to_ascii_lowercase().contains("socks") {
        ProxyKind::Socks5
    } else {
        ProxyKind::Http
    };
    let rest = rest.rsplit_once('@').map_or(rest, |(_, h)| h);
    let rest = rest.trim_end_matches('/');
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (h, p.parse().unwrap_or(0)),
        _ => (rest, 0),
    };
    (!host.is_empty()).then(|| (kind, host.to_owned(), port))
}

/// Taiga v1 `settings.xml`: slash paths `a/b/c` are element `a`, child `b`, attribute `c`.
pub fn parse_settings_xml(xml: &str) -> Result<TaigaSettings> {
    let text = remove_invalid_char_refs(xml);
    let doc = document(&text)?;
    let root = doc.root_element();
    if !root.has_tag_name("settings") {
        return Err("not a Taiga settings file (no <settings>)".into());
    }
    let attr = |path: &str| -> Option<String> {
        let parts: Vec<&str> = path.split('/').collect();
        let (attr, elems) = parts.split_last()?;
        let mut node = root;
        for e in elems {
            node = child(node, e)?;
        }
        node.attribute(*attr).map(str::to_owned)
    };
    let b = |path: &str| attr(path).map(|v| flag(&v));
    let n = |path: &str| attr(path).and_then(|v| v.trim().parse::<u32>().ok());
    let mut s = TaigaSettings {
        active_service: attr("account/update/activeservice").filter(|v| !v.is_empty()),
        anilist_username: attr("account/anilist/username").filter(|v| !v.trim().is_empty()),
        title_language: attr("program/list/action/titlelang").map(|v| title_language(&v)),
        autostart: b("program/general/autostart"),
        close_to_tray: b("program/general/close"),
        minimize_to_tray: b("program/general/minimize"),
        start_minimized: b("program/startup/minimize"),
        check_updates: b("program/startup/checkversion"),
        scan_library: b("program/startup/checkeps"),
        sync_enabled: b("program/general/enablesync"),
        detection_enabled: b("program/general/enablerecognition"),
        poll_interval_secs: n("recognition/general/detectioninterval"),
        update_delay_secs: n("account/update/delay"),
        wait_for_close: b("account/update/waitplayer"),
        ask_confirmation: b("account/update/asktoconfirm"),
        ignore_outside_library: b("account/update/outofroot"),
        proxy: attr("program/proxy/host")
            .and_then(|h| parse_proxy(&h))
            .map(|(k, h, p)| {
                (
                    k,
                    h,
                    p,
                    attr("program/proxy/username").unwrap_or_default(),
                    attr("program/proxy/password").unwrap_or_default(),
                )
            }),
        ..Default::default()
    };
    if let Some(anime) = child(root, "anime") {
        if let Some(folders) = child(anime, "folders") {
            s.library_folders = folders
                .children()
                .filter(|n| n.has_tag_name("root"))
                .filter_map(|n| n.attribute("folder"))
                .filter(|f| !f.trim().is_empty())
                .map(PathBuf::from)
                .collect();
        }
        if let Some(items) = child(anime, "items") {
            for i in items.children().filter(|n| n.has_tag_name("item")) {
                let Some(id) = i.attribute("id").and_then(|v| v.parse::<u32>().ok()) else {
                    continue;
                };
                let folder = i.attribute("folder").unwrap_or_default().trim().to_owned();
                let synonyms: Vec<String> = i
                    .attribute("titles")
                    .unwrap_or_default()
                    .split("; ")
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned)
                    .collect();
                if id > 0 && (!folder.is_empty() || !synonyms.is_empty()) {
                    s.anime.push(TaigaAnimeSettings {
                        anime_id: AnimeId(id),
                        folder,
                        synonyms,
                    });
                }
            }
        }
    }
    Ok(s)
}

// ---- settings.json (Taiga 2) --------------------------------------------------------------

/// A key as a flat dotted name (`"library.folders"`) or a nested path.
fn json_key<'a>(v: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    if let Some(x) = v.get(key) {
        return Some(x);
    }
    key.split('.').try_fold(v, |node, part| node.get(part))
}

/// Taiga 2 (Qt) `settings.json`, plus `accounts.json` for the AniList username.
pub fn parse_settings_json(json: &str, accounts: Option<&str>) -> Result<TaigaSettings> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let b = |k: &str| json_key(&v, k).and_then(|x| x.as_bool());
    let n = |k: &str| json_key(&v, k).and_then(|x| x.as_u64());
    let st = |k: &str| json_key(&v, k).and_then(|x| x.as_str()).map(str::to_owned);
    let proxy = st("network.proxy.host")
        .filter(|h| !h.trim().is_empty())
        .map(|host| {
            let kind = if st("network.proxy.type").as_deref() == Some("socks5") {
                ProxyKind::Socks5
            } else {
                ProxyKind::Http
            };
            let port = json_key(&v, "network.proxy.port")
                .and_then(|x| x.as_i64())
                .filter(|p| (1..=65535).contains(p))
                .unwrap_or(0) as u16;
            (
                kind,
                host,
                port,
                st("network.proxy.username").unwrap_or_default(),
                st("network.proxy.password").unwrap_or_default(),
            )
        });
    let username = accounts
        .and_then(|a| serde_json::from_str::<serde_json::Value>(a).ok())
        .and_then(|a| {
            json_key(&a, "anilist.username")
                .and_then(|x| x.as_str())
                .map(str::to_owned)
        })
        .filter(|u| !u.trim().is_empty());
    Ok(TaigaSettings {
        active_service: st("sync.service"),
        anilist_username: username,
        library_folders: json_key(&v, "library.folders")
            .and_then(|x| x.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|f| f.as_str())
                    .filter(|f| !f.trim().is_empty())
                    .map(PathBuf::from)
                    .collect()
            })
            .unwrap_or_default(),
        title_language: st("library.titleLanguage").map(|l| title_language(&l)),
        sync_enabled: b("sync.enabled"),
        detection_enabled: b("track.detection.enabled"),
        // Taiga 2 stores the interval in milliseconds.
        poll_interval_secs: n("track.detection.interval").map(|ms| (ms / 1000).max(1) as u32),
        update_delay_secs: n("track.update.delay").map(|s| s as u32),
        wait_for_close: st("track.update.trigger").map(|t| t == "onPlayerClose"),
        ignore_outside_library: b("track.update.libraryOnly"),
        proxy,
        ..Default::default()
    })
}

// ---- db/anime.xml -------------------------------------------------------------------------

/// Cached titles of AniList anime from Taiga's database (`<id name="anilist">`).
pub fn parse_anime_db(xml: &str) -> Result<Vec<Anime>> {
    let text = clean(xml);
    let doc = document(&text)?;
    let root = doc.root_element();
    let mut out = Vec::new();
    for a in root.children().filter(|n| n.has_tag_name("anime")) {
        let id = a
            .children()
            .filter(|n| n.has_tag_name("id") && n.attribute("name") == Some("anilist"))
            .find_map(|n| n.text().and_then(|t| t.trim().parse::<u32>().ok()))
            .filter(|&i| i > 0);
        let Some(id) = id else { continue };
        let mut anime = Anime::new(AnimeId(id));
        anime.titles = Titles {
            romaji: text_of(a, "title").unwrap_or_default(),
            english: text_of(a, "english").unwrap_or_default(),
            native: text_of(a, "japanese").unwrap_or_default(),
            user_preferred: String::new(),
        };
        anime.synonyms = a
            .children()
            .filter(|n| n.has_tag_name("synonym"))
            .filter_map(|n| {
                let t: String = n.children().filter_map(|c| c.text()).collect();
                let t = t.trim().to_owned();
                (!t.is_empty()).then_some(t)
            })
            .collect();
        anime.episodes = int_of::<u32>(a, "episode_count").filter(|&e| e > 0);
        anime.cover_url = text_of(a, "image").filter(|u| u.starts_with("http"));
        if !anime.titles.romaji.is_empty() || !anime.titles.english.is_empty() {
            out.push(anime);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = include_str!("../tests/fixtures/v1/data/user/tester@anilist/anime.xml");
    const HISTORY: &str = include_str!("../tests/fixtures/v1/data/user/tester@anilist/history.xml");
    const SETTINGS: &str = include_str!("../tests/fixtures/v1/data/settings.xml");
    const DB: &str = include_str!("../tests/fixtures/v1/data/db/anime.xml");
    const V2: &str = include_str!("../tests/fixtures/v2/settings.json");

    #[test]
    fn list_maps_status_dates_and_rewatching() {
        let list = parse_list(LIST).unwrap();
        assert_eq!(list.len(), 4);
        let frieren = &list[0];
        assert_eq!(frieren.anime_id, AnimeId(154587));
        assert_eq!(frieren.status, ListStatus::Completed);
        assert_eq!(
            (frieren.progress, frieren.score, frieren.repeat),
            (12, 95, 1)
        );
        assert_eq!(frieren.started_at, FuzzyDate::parse("2023-09-29"));
        assert_eq!(frieren.notes, "Best of the season & more");
        assert_eq!(frieren.last_updated, 1_711_100_000);
        assert!(list[1].private && list[1].completed_at.is_empty());
        assert_eq!(list[2].status, ListStatus::Repeating);
        assert_eq!(list[2].progress, 15, "rewatch progress");
        assert_eq!(list[3].status, ListStatus::Planning);
    }

    #[test]
    fn history_items_and_queue() {
        let h = parse_history(HISTORY, 3600).unwrap();
        assert_eq!(h.items.len(), 3);
        // 2024-01-11 20:15:00 at UTC+1 = 19:15 UTC.
        assert_eq!(h.items[0].time, 1_705_000_500);
        assert_eq!(h.items[0].episode, 2);
        assert_eq!(h.queue.len(), 3);
        assert_eq!(h.queue[1].status, Some(ListStatus::Current));
        assert_eq!(h.queue[1].started_at, Some(FuzzyDate::parse("2024-02-01")));
        assert!(h.queue[2].delete);
        assert_eq!(h.queue[0].score, None);
    }

    #[test]
    fn settings_xml_maps_keys() {
        let s = parse_settings_xml(SETTINGS).unwrap();
        assert_eq!(s.active_service.as_deref(), Some("anilist"));
        assert_eq!(s.anilist_username.as_deref(), Some("tester"));
        assert_eq!(
            s.library_folders,
            [
                PathBuf::from(r"D:\Anime"),
                PathBuf::from(r"E:\Series & Movies")
            ]
        );
        assert_eq!(
            s.anime.len(),
            1,
            "items without folder or titles are skipped"
        );
        assert_eq!(s.anime[0].synonyms, ["Sousou no Frieren", "Frieren"]);
        assert_eq!(s.title_language, Some(TitleLanguage::English));
        assert_eq!(s.autostart, Some(true));
        assert_eq!(s.close_to_tray, Some(true));
        assert_eq!(s.start_minimized, Some(true));
        assert_eq!(s.check_updates, Some(false));
        assert_eq!(s.scan_library, Some(true));
        assert_eq!(s.sync_enabled, Some(false));
        assert_eq!(s.update_delay_secs, Some(90));
        assert_eq!(s.poll_interval_secs, Some(5));
        assert_eq!(s.ask_confirmation, Some(false));
        assert_eq!(s.ignore_outside_library, Some(true));
        assert_eq!(
            s.proxy,
            Some((
                ProxyKind::Socks5,
                "127.0.0.1".into(),
                1080,
                String::new(),
                String::new()
            ))
        );
    }

    #[test]
    fn settings_json_maps_keys() {
        let s = parse_settings_json(V2, Some(r#"{"anilist":{"username":"nested"}}"#)).unwrap();
        assert_eq!(s.anilist_username.as_deref(), Some("nested"));
        assert_eq!(s.title_language, Some(TitleLanguage::Native));
        assert_eq!(s.detection_enabled, Some(false));
        assert_eq!(s.poll_interval_secs, Some(4));
        assert_eq!(s.update_delay_secs, Some(60));
        assert_eq!(s.wait_for_close, Some(true));
        assert_eq!(s.proxy.as_ref().map(|p| p.2), Some(8080));
        let flat = parse_settings_json(r#"{"library.folders":["/a"]}"#, None).unwrap();
        assert_eq!(flat.library_folders, [PathBuf::from("/a")]);
        assert!(parse_settings_json("[", None).is_err());
    }

    #[test]
    fn anime_db_keeps_anilist_ids() {
        let db = parse_anime_db(DB).unwrap();
        assert_eq!(db.len(), 1);
        assert_eq!(db[0].id, AnimeId(154587));
        assert_eq!(db[0].titles.english, "Frieren: Beyond Journey's End");
        assert_eq!(db[0].titles.native, "葬送のフリーレン");
        assert_eq!(db[0].synonyms, ["Frieren at the Funeral"]);
        assert_eq!(db[0].episodes, Some(28));
    }

    #[test]
    fn cleaning_and_errors() {
        assert_eq!(
            remove_invalid_char_refs("a&#1;b&#x41;&#10;"),
            "ab&#x41;&#10;"
        );
        assert!(
            parse_list("<library><anime><id>x</id></anime></library>")
                .unwrap()
                .is_empty()
        );
        assert!(parse_list("<history/>").is_err());
        assert!(parse_list("<<<").is_err());
        assert_eq!(parse_local_time("1970-01-02 00:00:00", 0), Some(86_400));
        assert_eq!(parse_local_time("2024-13-01 00:00:00", 0), None);
        assert_eq!(
            parse_proxy("user@proxy:3128"),
            Some((ProxyKind::Http, "proxy".into(), 3128))
        );
    }
}
