//! Search (section 12): feed-search URLs, Seanime-style smart query builders, provider
//! capabilities, result normalization/previews, batch heuristics and "which episodes to look
//! for". Pure; the service runs the fetches.

use crate::model::{AnimeView, ParsedRelease, TorrentItem};
use crate::util::{format_rfc3339, format_size, levenshtein_ci, ordinal, url_encode};
use seiton_core::{AiringStatus, FuzzyDate, ListStatus, MediaFormat};
use seiton_matching::{extract_part_number, extract_season_number, normalize_title};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Replace `%title%` in a search template with the URL-encoded query (6.3). Templates
/// without `%title%` are returned unchanged.
pub fn search_url(template: &str, query: &str) -> String {
    template.replace("%title%", &url_encode(query))
}

/// Smart-search filters a provider supports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SmartFilter {
    Batch,
    EpisodeNumber,
    Resolution,
    Query,
    BestReleases,
}

/// Provider capabilities (12.2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderSettings {
    pub can_smart_search: bool,
    pub smart_filters: Vec<SmartFilter>,
    pub can_search: bool,
}

/// Capabilities by source id.
pub fn provider_settings(source_id: &str, has_search_url: bool) -> ProviderSettings {
    use SmartFilter::*;
    match source_id {
        "nyaa" => ProviderSettings {
            can_smart_search: true,
            smart_filters: vec![Query, EpisodeNumber, Resolution, Batch, BestReleases],
            can_search: true,
        },
        "animetosho" => ProviderSettings {
            can_smart_search: true,
            smart_filters: vec![Query, EpisodeNumber, Resolution, Batch],
            can_search: true,
        },
        // SubsPlease has no search URL: "search" filters the latest feed client-side.
        "subsplease" => ProviderSettings {
            can_smart_search: false,
            smart_filters: vec![],
            can_search: true,
        },
        _ => ProviderSettings {
            can_smart_search: false,
            smart_filters: vec![],
            can_search: has_search_url,
        },
    }
}

/// `sanitize_for_search` (12.4).
pub fn sanitize_for_search(s: &str) -> String {
    let r: String = s
        .chars()
        .map(|c| {
            if "()[]{}|\"'~*?\\^!".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    r.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Denoised, else clean base, else normalized title.
pub fn base_title(title: &str) -> String {
    let n = normalize_title(title);
    if !n.denoised_title.is_empty() {
        n.denoised_title
    } else if !n.clean_base_title.is_empty() {
        n.clean_base_title
    } else {
        n.normalized
    }
}

pub fn build_season_query(title: &str, season: u32) -> String {
    let b = sanitize_for_search(&base_title(title));
    if season <= 1 {
        return b;
    }
    format!(
        "({b} S{season:02} | {b} S{season} | {b} Season {season} | {b} {} Season)",
        ordinal(season)
    )
}

fn roman(n: u32) -> &'static str {
    ["", "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX"]
        .get(n as usize)
        .copied()
        .unwrap_or("")
}

pub fn build_part_query(title: &str, part: u32) -> String {
    let b = sanitize_for_search(&base_title(title));
    if part <= 1 {
        return b;
    }
    let r = roman(part);
    if r.is_empty() {
        format!("({b} Part {part} | {b} {} Cour)", ordinal(part))
    } else {
        format!(
            "({b} Part {part} | {b} Part {r} | {b} {} Cour)",
            ordinal(part)
        )
    }
}

/// Search titles plus season/part signals (`build_smart_search_titles`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SmartTitles {
    pub titles: Vec<String>,
    pub season: u32,
    pub part: u32,
}

pub fn build_smart_search_titles(titles: &[String]) -> SmartTitles {
    let mut out = SmartTitles::default();
    let mut seen = HashSet::new();
    let mut add = |out: &mut SmartTitles, s: String| {
        let s = sanitize_for_search(&s);
        if !s.is_empty() && seen.insert(s.to_lowercase()) {
            out.titles.push(s);
        }
    };
    for t in titles.iter().filter(|t| !t.is_empty()) {
        if out.season == 0 {
            let s = extract_season_number(t);
            if s > 0 {
                out.season = s as u32;
            }
        }
        if out.part == 0 {
            let p = extract_part_number(t);
            if p > 0 {
                out.part = p as u32;
            }
        }
        let n = normalize_title(t);
        add(&mut out, n.denoised_title);
        add(&mut out, n.clean_base_title);
        let prefix = t
            .split_once(':')
            .map(|(a, _)| a)
            .or_else(|| t.split_once(" - ").map(|(a, _)| a));
        if let Some(p) = prefix
            && p.trim().chars().count() >= 5
        {
            add(&mut out, p.trim().to_string());
        }
    }
    out
}

/// Seanime `CleanMediaTitle` (simple search).
pub fn clean_media_title(t: &str) -> String {
    t.replace(" - ", " ")
        .chars()
        .filter(|c| !":!';*()[]".contains(*c))
        .collect::<String>()
        .trim()
        .to_string()
}

/// Media data for searches (Seanime `SearchMedia`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchMedia {
    pub id: u32,
    pub status: Option<AiringStatus>,
    pub format: Option<MediaFormat>,
    pub english_title: Option<String>,
    pub romaji_title: String,
    /// -1 unknown.
    pub episode_count: i32,
    pub current_episode_count: i32,
    pub absolute_season_offset: u32,
    /// Synonyms that carry a season number.
    pub synonyms: Vec<String>,
    pub is_adult: bool,
    pub end_date: FuzzyDate,
}

impl SearchMedia {
    pub fn from_view(a: &AnimeView, offset: u32) -> Self {
        SearchMedia {
            id: a.id.0,
            status: a.status,
            format: a.format,
            english_title: Some(a.english_title.clone()).filter(|s| !s.is_empty()),
            romaji_title: if a.romaji_title.is_empty() {
                a.preferred_title.clone()
            } else {
                a.romaji_title.clone()
            },
            episode_count: a.episode_count.map_or(-1, |n| n as i32),
            current_episode_count: a.current_episode_count().map_or(-1, |n| n as i32),
            absolute_season_offset: offset,
            synonyms: a
                .synonyms
                .iter()
                .filter(|s| seiton_matching::value_contains_season(s))
                .cloned()
                .collect(),
            is_adult: a.is_adult,
            end_date: a.date_end,
        }
    }
    pub fn is_movie(&self) -> bool {
        self.format == Some(MediaFormat::Movie)
    }
    pub fn is_movie_or_single_episode(&self) -> bool {
        self.is_movie() || self.episode_count == 1
    }
    pub fn all_titles(&self) -> Vec<String> {
        let mut v = vec![self.romaji_title.clone()];
        v.extend(self.english_title.clone());
        v.extend(self.synonyms.iter().cloned());
        v.retain(|s| !s.is_empty());
        v
    }
}

/// Smart search options (12.2).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartSearchOptions {
    pub query: String,
    pub batch: bool,
    /// 0 = any.
    pub episode_number: u32,
    /// `"1080"`, `"720"`, `"540"`, `"480"` or empty.
    pub resolution: String,
    pub best_releases: bool,
}

/// The smart query for Nyaa/AnimeTosho (12.4, Seiton design U-3). Second element: the
/// absolute-number fallback query, if any.
pub fn smart_query(media: &SearchMedia, o: &SmartSearchOptions) -> (String, Option<String>) {
    let mut titles = vec![media.romaji_title.clone()];
    titles.extend(media.english_title.clone());
    titles.extend(media.synonyms.iter().cloned());
    let st = build_smart_search_titles(&titles);
    let title_expr = if !o.query.trim().is_empty() {
        sanitize_for_search(&o.query)
    } else if st.season > 1 {
        let mut seen = HashSet::new();
        let parts: Vec<String> = titles
            .iter()
            .filter(|t| seen.insert(base_title(t)))
            .take(2)
            .map(|t| build_season_query(t, st.season))
            .collect();
        format!("({})", parts.join(" | "))
    } else if st.part > 1 {
        build_part_query(&titles[0], st.part)
    } else {
        let firsts: Vec<&String> = st.titles.iter().take(3).collect();
        if firsts.is_empty() {
            String::new()
        } else {
            format!(
                "(\"{}\")",
                firsts
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join("\"|\"")
            )
        }
    };
    let n = o.episode_number;
    let pad = |n: u32| {
        if n < 100 {
            format!("{n:02}")
        } else {
            n.to_string()
        }
    };
    let episode_expr = if !o.batch && n > 0 {
        let mut e = format!("({}|E{}", pad(n), pad(n));
        if st.season > 1 {
            e.push_str(&format!("|S{:02}E{}", st.season, pad(n)));
        }
        e.push(')');
        e
    } else {
        String::new()
    };
    let res_expr = if o.resolution.is_empty() {
        String::new()
    } else {
        format!("(\"{r}p\"|{r})", r = o.resolution)
    };
    let batch_expr = {
        let mut b = String::from("(batch|complete|BD|BluRay|\"Blu-ray\"|BDRip");
        if media.episode_count > 0 {
            b.push_str(&format!("|\"01-{:02}\"", media.episode_count));
        }
        b.push(')');
        b
    };
    let join = |parts: &[&str]| {
        parts
            .iter()
            .filter(|p| !p.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let main = join(&[
        &title_expr,
        if o.batch { &batch_expr } else { &episode_expr },
        &res_expr,
    ]);
    let absolute = (media.absolute_season_offset > 0 && n > 0 && !o.batch).then(|| {
        let abs = n + media.absolute_season_offset;
        let base = sanitize_for_search(&base_title(&media.romaji_title));
        join(&[&base, &format!("({abs}|{})", pad(abs)), &res_expr])
    });
    (main, absolute)
}

/// Nyaa smart search URL (`f=2` = trusted only for best releases).
pub fn nyaa_url(query: &str, best: bool) -> String {
    format!(
        "https://nyaa.si/?page=rss&c=1_2&f={}&q={}",
        if best { 2 } else { 0 },
        url_encode(query)
    )
}

pub fn animetosho_url(query: &str) -> String {
    format!(
        "{}?only_tor=1&q={}",
        crate::feed::ANIMETOSHO_FEED,
        url_encode(query)
    )
}

/// A search result (Seanime `AnimeTorrent`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderTorrent {
    pub provider: String,
    pub name: String,
    /// RFC 3339.
    pub date: String,
    pub size: u64,
    pub formatted_size: String,
    /// -1 unknown.
    pub seeders: i64,
    pub leechers: i64,
    pub download_count: i64,
    /// Details page.
    pub link: String,
    pub download_url: String,
    pub magnet_link: Option<String>,
    pub info_hash: String,
    pub resolution: String,
    pub is_batch: bool,
    /// -1 unknown.
    pub episode_number: i64,
    pub release_group: String,
    pub is_best_release: bool,
    pub confirmed: bool,
    /// Min Levenshtein distance of the parsed title to the media titles (1000 = none).
    pub distance: usize,
    /// The underlying feed item (for downloading).
    pub item: TorrentItem,
}

impl ProviderTorrent {
    pub fn from_item(t: &TorrentItem) -> Self {
        ProviderTorrent {
            provider: t.source_id.clone(),
            name: t.title.clone(),
            date: t.pub_date.map(format_rfc3339).unwrap_or_default(),
            size: t.size,
            formatted_size: if t.size > 0 {
                format_size(t.size)
            } else {
                String::new()
            },
            seeders: t.seeders.map_or(-1, i64::from),
            leechers: t.leechers.map_or(-1, i64::from),
            download_count: t.downloads.map_or(-1, i64::from),
            link: t.info_link.clone().unwrap_or_else(|| t.link.clone()),
            download_url: if t.link.starts_with("magnet:") {
                String::new()
            } else {
                t.link.clone()
            },
            magnet_link: t.magnet.clone(),
            info_hash: t.info_hash.clone().unwrap_or_default(),
            is_best_release: t.extra.get("nyaa:trusted").is_some_and(|v| v == "Yes"),
            episode_number: -1,
            distance: 1000,
            item: t.clone(),
            ..Default::default()
        }
    }
}

/// Normalize, dedupe and sort results (12.3): empty hash := name, best releases first, dedupe
/// by hash (first wins), then sort by best release then seeders descending (stable).
pub fn merge_results(
    lists: Vec<Vec<ProviderTorrent>>,
    media: &SearchMedia,
) -> Vec<ProviderTorrent> {
    let mut all: Vec<ProviderTorrent> = lists.into_iter().flatten().collect();
    for t in &mut all {
        if t.info_hash.is_empty() {
            t.info_hash = t.name.clone();
        }
        let parsed = ParsedRelease::parse(&t.name);
        t.distance = media
            .all_titles()
            .iter()
            .map(|title| levenshtein_ci(&parsed.title, title))
            .min()
            .unwrap_or(1000);
    }
    all.sort_by_key(|t| !t.is_best_release);
    let mut seen = HashSet::new();
    all.retain(|t| seen.insert(t.info_hash.to_ascii_lowercase()));
    sort_results(&mut all);
    all
}

/// Best release first, then seeders descending (unknown last), then newest first.
pub fn sort_results(v: &mut [ProviderTorrent]) {
    v.sort_by(|a, b| {
        b.is_best_release
            .cmp(&a.is_best_release)
            .then(b.seeders.cmp(&a.seeders))
            .then(b.date.cmp(&a.date))
    });
}

/// A search result row with its episode preview (12.5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentPreview {
    pub torrent: ProviderTorrent,
    /// None = batch or unknown episode.
    pub episode: Option<u32>,
}

/// `is_probably_same_episode`.
pub fn is_probably_same_episode(parsed: &[u32], requested: u32, offset: u32) -> bool {
    parsed.len() == 1 && (parsed[0] == requested || parsed[0] == requested + offset)
}

/// `createAnimeTorrentPreview` (12.5).
pub fn preview(
    mut t: ProviderTorrent,
    media: &SearchMedia,
    requested_episode: u32,
    has_metadata: bool,
) -> TorrentPreview {
    let parsed = ParsedRelease::parse(&t.name);
    // Seanime also treats every "best release" as a batch (SeaDex releases are); Seiton's best
    // releases are Nyaa-trusted torrents, which are usually single episodes.
    let is_batch =
        t.is_batch || (!media.is_movie_or_single_episode() && parsed.episode_numbers.len() != 1);
    t.is_batch |= is_batch;
    if t.release_group.is_empty() {
        t.release_group = parsed.release_group.clone();
    }
    if t.resolution.is_empty() {
        t.resolution = parsed.video_resolution.clone();
    }
    if t.formatted_size.is_empty() && t.size > 0 {
        t.formatted_size = format_size(t.size);
    }
    if is_batch {
        return TorrentPreview {
            torrent: t,
            episode: None,
        };
    }
    if t.episode_number == -1 && parsed.episode_numbers.len() == 1 {
        t.episode_number = i64::from(parsed.episode_numbers[0]);
    }
    if t.confirmed {
        t.episode_number = i64::from(requested_episode);
    }
    if t.episode_number == -1 && media.is_movie_or_single_episode() {
        t.episode_number = 1;
    }
    if has_metadata {
        let offset = media.absolute_season_offset;
        if t.episode_number >= 0
            && media.current_episode_count >= 0
            && t.episode_number > i64::from(media.current_episode_count)
        {
            t.episode_number -= i64::from(offset);
        }
        if is_probably_same_episode(&parsed.episode_numbers, requested_episode, offset) {
            return TorrentPreview {
                torrent: t,
                episode: Some(requested_episode),
            };
        }
        return TorrentPreview {
            torrent: t,
            episode: None,
        };
    }
    let ep = (t.episode_number > 0).then_some(t.episode_number as u32);
    TorrentPreview {
        torrent: t,
        episode: ep,
    }
}

/// Search cache TTL in seconds (`TestSearchCacheTTL`).
pub fn search_cache_ttl(empty: bool, smart_wanted_previews_but_none: bool, releasing: bool) -> i64 {
    if empty || smart_wanted_previews_but_none {
        60
    } else if releasing {
        300
    } else {
        1800
    }
}

/// Cache keys (12.3).
pub fn smart_cache_key(media_id: u32, o: &SmartSearchOptions) -> String {
    format!(
        "m{media_id}-{}-{}-{}-{}-{}",
        o.query, o.episode_number, o.resolution, o.best_releases, o.batch
    )
}
pub fn simple_cache_key(media_id: u32, query: &str) -> String {
    format!("s{media_id}-{query}")
}

// ---- batches and missing episodes (12.5) -----------------------------------------------

/// `should_search_batch`.
pub fn should_search_batch(media: &SearchMedia, today: FuzzyDate) -> bool {
    if media.is_movie() || !matches!(media.status, Some(AiringStatus::Finished)) {
        return false;
    }
    if media.end_date.is_complete()
        && let (Some(end), Some(now)) = (media.end_date.to_days(), today.to_days())
        && end > now - 14
    {
        return false;
    }
    true
}

/// `validate_batch_results`.
pub fn validate_batch_results(ts: &[ProviderTorrent]) -> bool {
    !ts.is_empty() && (ts.iter().map(|t| t.seeders).max().unwrap_or(-1) >= 15 || ts.len() > 2)
}

/// Episodes worth searching for (Seanime `entry_download_info`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadInfo {
    pub episodes_to_download: Vec<u32>,
    pub can_batch: bool,
    pub batch_all: bool,
    pub has_inaccurate_schedule: bool,
    pub absolute_offset: u32,
}

pub fn download_info(a: &AnimeView, local_main_episodes: &[u32], offset: u32) -> DownloadInfo {
    let mut info = DownloadInfo {
        absolute_offset: offset,
        has_inaccurate_schedule: a.next_airing_episode.is_none()
            && a.status == Some(AiringStatus::Releasing),
        ..Default::default()
    };
    if a.status == Some(AiringStatus::NotYetReleased) {
        return info;
    }
    let Some(current) = a.current_episode_count() else {
        return info;
    };
    let progress = if a.list_status == Some(ListStatus::Completed) {
        0
    } else {
        a.last_watched
    };
    info.episodes_to_download = (1..=current)
        .filter(|e| a.next_airing_episode.is_none_or(|n| *e < n))
        .filter(|e| *e > progress)
        .filter(|e| !local_main_episodes.contains(e))
        .collect();
    info.can_batch = a.status == Some(AiringStatus::Finished) && a.episode_count.unwrap_or(0) > 0;
    info.batch_all = info.can_batch && local_main_episodes.is_empty() && progress == 0;
    info
}

/// Default of the drawer's Batch switch (`shouldLookForBatches`). Off for shows still
/// airing (`can_batch` needs FINISHED) and, unlike Seanime, when more than one episode is
/// already downloaded (`downloaded` = local main episodes): the missing ones are then
/// usually single episodes, not a whole season (D-43).
pub fn should_look_for_batches(
    info: &DownloadInfo,
    downloaded: usize,
    end_date: FuzzyDate,
    today: FuzzyDate,
) -> bool {
    let recent = match (end_date.to_days(), today.to_days()) {
        (Some(end), Some(now)) => now - 6 < end,
        _ => false,
    };
    info.can_batch && !info.episodes_to_download.is_empty() && !recent && downloaded <= 1
}

/// SubsPlease "search": case-insensitive substring filter of the latest feed.
pub fn filter_latest(items: &[TorrentItem], query: &str) -> Vec<TorrentItem> {
    let q = query.to_lowercase();
    items
        .iter()
        .filter(|i| i.title.to_lowercase().contains(&q))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_core::AnimeId;

    #[test]
    fn query_builders() {
        assert_eq!(
            build_season_query("Mushoku Tensei II Part 2", 2),
            "(mushoku tensei S02 | mushoku tensei S2 | mushoku tensei Season 2 | mushoku tensei 2nd Season)"
        );
        assert_eq!(
            build_part_query("Mushoku Tensei II Part 2", 2),
            "(mushoku tensei Part 2 | mushoku tensei Part II | mushoku tensei 2nd Cour)"
        );
        assert_eq!(sanitize_for_search("Re:Zero (2nd) [x]"), "Re:Zero 2nd x");
        assert_eq!(
            clean_media_title("Steins;Gate 0 - Test (TV)"),
            "SteinsGate 0 Test TV"
        );
        let st = build_smart_search_titles(&[
            "Bungou Stray Dogs 5th Season".into(),
            "Bungou Stray Dogs".into(),
        ]);
        assert_eq!(st.season, 5);
        let st = build_smart_search_titles(&["Sword Art Online: Alicization".into()]);
        assert!(st.titles.iter().any(|t| t == "Sword Art Online"));
        assert_eq!(
            search_url("https://x/?q=%title%", "a b&c"),
            "https://x/?q=a%20b%26c"
        );
    }

    fn media() -> SearchMedia {
        SearchMedia {
            id: 1,
            status: Some(AiringStatus::Finished),
            format: Some(MediaFormat::Tv),
            romaji_title: "Sousou no Frieren".into(),
            episode_count: 28,
            current_episode_count: 28,
            ..Default::default()
        }
    }

    #[test]
    fn smart_queries() {
        let (q, abs) = smart_query(
            &media(),
            &SmartSearchOptions {
                episode_number: 5,
                resolution: "1080".into(),
                ..Default::default()
            },
        );
        assert!(q.starts_with("(\""), "{q}");
        assert!(q.ends_with("(05|E05) (\"1080p\"|1080)"), "{q}");
        assert!(abs.is_none());
        let mut m = media();
        m.absolute_season_offset = 12;
        let (q, abs) = smart_query(
            &m,
            &SmartSearchOptions {
                batch: true,
                ..Default::default()
            },
        );
        assert!(q.contains("(batch|complete|BD|BluRay|\"Blu-ray\"|BDRip|\"01-28\")"));
        assert!(abs.is_none());
        let (_, abs) = smart_query(
            &m,
            &SmartSearchOptions {
                episode_number: 1,
                ..Default::default()
            },
        );
        assert!(abs.unwrap().ends_with("(13|13)"));
    }

    fn pt(name: &str, hash: &str, seeders: i64, best: bool) -> ProviderTorrent {
        ProviderTorrent {
            name: name.into(),
            info_hash: hash.into(),
            seeders,
            is_best_release: best,
            episode_number: -1,
            ..Default::default()
        }
    }

    #[test]
    fn merging() {
        let r = merge_results(
            vec![vec![
                pt("[A] Sousou no Frieren - 01", "hash-2", 10, false),
                pt("[B] Sousou no Frieren - 01", "best", 1, true),
                pt("[C] Sousou no Frieren - 01", "hash-2", 99, false),
                pt("[D] Sousou no Frieren - 01 (720p)", "", 20, false),
            ]],
            &media(),
        );
        let hashes: Vec<&str> = r.iter().map(|t| t.info_hash.as_str()).collect();
        assert_eq!(
            hashes,
            ["best", "[D] Sousou no Frieren - 01 (720p)", "hash-2"]
        );
        assert_eq!(r[2].seeders, 10);
        assert_eq!(r[0].distance, 0);
    }

    #[test]
    fn previews() {
        let m = SearchMedia {
            episode_count: 12,
            current_episode_count: 12,
            absolute_season_offset: 12,
            ..media()
        };
        assert_eq!(
            preview(pt("[G] Show - 01-12", "", 1, false), &m, 1, true).episode,
            None
        );
        assert_eq!(
            preview(pt("[G] Show - 01", "", 1, false), &m, 1, true).episode,
            Some(1)
        );
        let p = preview(pt("[G] Show - 13", "", 1, false), &m, 1, true);
        assert_eq!(p.episode, Some(1));
        assert_eq!(p.torrent.episode_number, 1);
        let movie = SearchMedia {
            format: Some(MediaFormat::Movie),
            episode_count: 1,
            ..media()
        };
        assert_eq!(
            preview(pt("[G] Movie (1080p)", "", 1, false), &movie, 1, false)
                .torrent
                .episode_number,
            1
        );
    }

    #[test]
    fn batch_rules() {
        let today = FuzzyDate::new(2024, 6, 30);
        let mut m = media();
        m.end_date = FuzzyDate::new(2024, 6, 1);
        assert!(should_search_batch(&m, today));
        m.end_date = FuzzyDate::new(2024, 6, 16);
        assert!(should_search_batch(&m, today));
        m.end_date = FuzzyDate::new(2024, 6, 20);
        assert!(!should_search_batch(&m, today));
        m.end_date = FuzzyDate::new(2024, 6, 29);
        assert!(!should_search_batch(&m, today));
        m.end_date = FuzzyDate::default();
        assert!(should_search_batch(&m, today));
        m.end_date = FuzzyDate::new(2024, 6, 0);
        assert!(should_search_batch(&m, today));
        m.status = Some(AiringStatus::Releasing);
        assert!(!should_search_batch(&m, today));
        let movie = SearchMedia {
            format: Some(MediaFormat::Movie),
            ..media()
        };
        assert!(!should_search_batch(&movie, today));
        assert!(!validate_batch_results(&[]));
        assert!(validate_batch_results(&[pt("a", "", 15, false)]));
        assert!(validate_batch_results(&[
            pt("a", "", 1, false),
            pt("b", "", 1, false),
            pt("c", "", 1, false)
        ]));
        assert!(!validate_batch_results(&[
            pt("a", "", 14, false),
            pt("b", "", 14, false)
        ]));
    }

    #[test]
    fn missing_episodes() {
        let mut a = AnimeView {
            id: AnimeId(1),
            status: Some(AiringStatus::Finished),
            episode_count: Some(12),
            last_watched: 3,
            list_status: Some(ListStatus::Current),
            ..Default::default()
        };
        let i = download_info(&a, &[4, 5], 0);
        assert_eq!(i.episodes_to_download, (6..=12).collect::<Vec<_>>());
        assert!(i.can_batch && !i.batch_all);
        a.status = Some(AiringStatus::NotYetReleased);
        assert!(download_info(&a, &[], 0).episodes_to_download.is_empty());
        a.status = Some(AiringStatus::Releasing);
        a.next_airing_episode = Some(8);
        a.last_watched = 5;
        assert_eq!(download_info(&a, &[], 0).episodes_to_download, [6, 7]);
        a.list_status = Some(ListStatus::Completed);
        assert_eq!(download_info(&a, &[], 0).episodes_to_download.len(), 7);
    }

    #[test]
    fn batch_default() {
        let mut a = AnimeView {
            id: AnimeId(1),
            status: Some(AiringStatus::Finished),
            episode_count: Some(12),
            date_end: FuzzyDate::new(2024, 3, 30),
            ..Default::default()
        };
        let today = FuzzyDate::new(2026, 10, 15);
        let batch = |a: &AnimeView, local: &[u32]| {
            should_look_for_batches(&download_info(a, local, 0), local.len(), a.date_end, today)
        };
        assert!(batch(&a, &[]));
        assert!(batch(&a, &[1]));
        // More than one episode on disk: look for single episodes.
        assert!(!batch(&a, &[1, 2]));
        // Still airing, or ended less than a week ago.
        a.status = Some(AiringStatus::Releasing);
        assert!(!batch(&a, &[]));
        a.status = Some(AiringStatus::Finished);
        a.date_end = FuzzyDate::new(2026, 10, 12);
        assert!(!batch(&a, &[]));
    }

    #[test]
    fn ttl() {
        assert_eq!(search_cache_ttl(true, false, true), 60);
        assert_eq!(search_cache_ttl(false, true, false), 60);
        assert_eq!(search_cache_ttl(false, false, true), 300);
        assert_eq!(search_cache_ttl(false, false, false), 1800);
    }
}
