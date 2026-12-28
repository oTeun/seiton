//! Search (section 12): feed-search URLs, Seanime-style smart query builders, provider
//! capabilities, result normalization/previews, batch heuristics and "which episodes to look
//! for". Pure; the service runs the fetches.

use crate::model::{AnimeView, ParsedRelease, TorrentItem};
use crate::util::{format_rfc3339, format_size, levenshtein_ci, url_encode};
use seiton_core::{AiringStatus, FuzzyDate, ListStatus, MediaFormat};
use seiton_matching::{extract_part_number, extract_season_number, normalize_title};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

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
    Query,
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
        "nyaa" | "nekobt" | "animetosho" => ProviderSettings {
            can_smart_search: true,
            smart_filters: vec![Query, EpisodeNumber, Batch],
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

/// The words of a title without season, part and filler, written together: names write one title
/// in several ways ("Ao Ashi", "Aoashi").
pub fn squeezed(title: &str) -> String {
    base_title(title).replace(' ', "")
}

/// The part of a title before its subtitle: "Mushoku Tensei III: Isekai ...".
pub fn before_subtitle(title: &str) -> Option<&str> {
    let (a, _) = title.split_once(':').or_else(|| title.split_once(" - "))?;
    Some(a.trim()).filter(|a| a.chars().count() >= 5)
}

fn roman(n: u32) -> &'static str {
    ["", "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX"]
        .get(n as usize)
        .copied()
        .unwrap_or("")
}

fn ordinal(n: u32) -> String {
    let end = match (n % 100, n % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{n}{end}")
}

/// `((a) | (b))`. Nyaa reads `|` from left to right without precedence, so `a b | c d` asks for
/// d too: every choice needs parentheses of its own.
fn any_of<S: AsRef<str>>(choices: &[S]) -> String {
    match choices {
        [] => String::new(),
        [one] => format!("({})", one.as_ref()),
        _ => {
            let each: Vec<String> = choices
                .iter()
                .map(|c| format!("({})", c.as_ref()))
                .collect();
            format!("({})", each.join(" | "))
        }
    }
}

/// How names write a season: `((S02) | (S2) | (Season 2) | (2nd Season))`, and `(II)` when a title
/// of the anime does.
fn season_words(season: u32, titles: &[String]) -> String {
    let mut words = vec![
        format!("S{season:02}"),
        format!("S{season}"),
        format!("Season {season}"),
        format!("{} Season", ordinal(season)),
    ];
    let numeral = roman(season);
    let mut own = titles.iter().flat_map(|t| t.split([' ', ':']));
    if !numeral.is_empty() && own.any(|w| w == numeral) {
        words.push(numeral.into());
    }
    any_of(&words)
}

/// How names write a part: `((Part 2) | (Part II) | (Cour 2))`.
fn part_words(part: u32) -> String {
    let mut words = vec![format!("Part {part}")];
    if !roman(part).is_empty() {
        words.push(format!("Part {}", roman(part)));
    }
    words.push(format!("Cour {part}"));
    any_of(&words)
}

/// The first number that `f` finds in one of `titles`; 0 = none.
fn first_number(titles: &[String], f: fn(&str) -> i32) -> u32 {
    let mut found = titles.iter().filter_map(|t| u32::try_from(f(t)).ok());
    found.find(|n| *n > 0).unwrap_or(0)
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
    /// The other ones, the user's own included.
    pub aliases: Vec<String>,
    /// Titles and synonyms of the seasons before this one, the first season last: names of a
    /// later one often have those, in a spelling AniList only gives there ("Ao Ashi").
    pub earlier: Vec<String>,
    /// It continues another show.
    pub prequel: bool,
    /// There are other shows with nearly its name.
    pub has_related: bool,
    /// Season and number on TVDB of the episode that is looked for.
    pub tvdb_episode: Option<(u32, u32)>,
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
            aliases: a
                .synonyms
                .iter()
                .filter(|s| !seiton_matching::value_contains_season(s))
                .chain(&a.user_synonyms)
                .cloned()
                .collect(),
            is_adult: a.is_adult,
            end_date: a.date_end,
            ..Default::default()
        }
    }
    /// Its own titles.
    fn main_titles(&self) -> Vec<String> {
        let mut v = vec![self.romaji_title.clone()];
        v.extend(self.english_title.clone());
        v.extend(self.synonyms.iter().cloned());
        v.retain(|s| !s.is_empty());
        v
    }
    /// The season its titles name; 0 = none.
    pub fn season(&self) -> u32 {
        first_number(&self.main_titles(), extract_season_number)
    }
    /// The part its titles name; 0 = none.
    pub fn part(&self) -> u32 {
        first_number(&self.main_titles(), extract_part_number)
    }
    pub fn is_movie(&self) -> bool {
        self.format == Some(MediaFormat::Movie)
    }
    pub fn is_movie_or_single_episode(&self) -> bool {
        self.is_movie() || self.episode_count == 1
    }
    pub fn all_titles(&self) -> Vec<String> {
        let mut v = self.main_titles();
        v.extend(self.aliases.iter().filter(|s| !s.is_empty()).cloned());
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
}

/// The search syntax a smart-search provider understands (issue #50). All return an empty
/// feed (HTTP 200, no items) for a query they cannot match, so the builders below only emit
/// forms checked against the live sites.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuerySyntax {
    /// `((a) | (b))` for a choice, see [`any_of`]. A word also finds the longer ones that start
    /// with it: `12` finds `12v2`, `S02` finds `S02E12`, and `10` finds `1080p`. A `"phrase"`
    /// works by itself, but empties a choice it is in.
    Nyaa,
    /// The same, except that a phrase works anywhere, and that a word is found inside others
    /// too: `ao ashi` finds "Taoshite" and "Subarashii".
    AnimeTosho,
    /// NekoBT: every term is required and there is no OR operator. `(a|b)` is read as "a and
    /// b", so queries are plain term lists: one title, then the episode number. Release names
    /// there rarely say `batch`, so a batch search is the title alone.
    NekoBt,
}

impl QuerySyntax {
    pub fn for_provider(source_id: &str) -> Self {
        match source_id {
            "nekobt" => QuerySyntax::NekoBt,
            "animetosho" => QuerySyntax::AnimeTosho,
            _ => QuerySyntax::Nyaa,
        }
    }
}

/// Episode number as release names write it: `05`, `13`, `100`.
fn pad_episode(n: u32) -> String {
    if n < 100 {
        format!("{n:02}")
    } else {
        n.to_string()
    }
}

/// The start of words that are in most names: a search for episode 10 finds every `1080p`.
const COMMON_NUMBERS: [&str; 6] = ["1080", "720", "480", "2160", "264", "265"];

/// What to search a site for (12.4).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SmartQuery {
    pub main: String,
    /// Asked too, for what cannot be in `main`.
    pub also: Option<String>,
    /// Asked when the others find little.
    pub fallback: Option<String>,
}

/// The titles to search for, each once and at most four: the anime's own two, those of the
/// first season for what they do not say, and other spellings of either.
fn search_titles(media: &SearchMedia, season: u32) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |title: &str| {
        let title = sanitize_for_search(&base_title(title));
        let words = |t: &str| t.split(' ').map(str::to_string).collect::<Vec<_>>();
        // A shorter title finds everything a longer one with the same words does.
        let covers = |a: &str, b: &str| {
            let b = words(b);
            // Not one as short as "K", which finds everything.
            a.len() > 3
                && words(a)
                    .iter()
                    .all(|w| b.iter().any(|x| x.starts_with(w.as_str())))
        };
        if title.is_empty() || out.iter().any(|t| covers(t, &title)) {
            return;
        }
        out.retain(|t| !covers(&title, t));
        out.push(title);
    };
    let mut own = vec![media.romaji_title.as_str()];
    own.extend(media.english_title.as_deref());
    for t in &own {
        add(t);
        // "Mushoku Tensei III - 08", "BLEACH S17E17".
        if let Some(t) = before_subtitle(t) {
            add(t);
        }
    }
    // A name of a later season can have any title of the show, and the season next to it.
    if season > 1 {
        media.synonyms.iter().for_each(|t| add(t));
    }
    let spelled: Vec<String> = own.iter().map(|t| squeezed(t)).collect();
    let others = media.aliases.iter().chain(&media.earlier);
    for t in others.filter(|t| spelled.contains(&squeezed(t))) {
        add(t);
    }
    out.truncate(4);
    out
}

/// Whether all words of `title` are short, and stand in a real title just so.
fn is_short_phrase(title: &str, media: &SearchMedia) -> bool {
    let all = media.all_titles();
    let mut real = all.iter().chain(&media.aliases).chain(&media.earlier);
    title.contains(' ')
        && title.split(' ').all(|w| w.len() <= 4)
        && real.any(|t| sanitize_for_search(t).to_lowercase().contains(title))
}

/// The smart query, in the provider's syntax.
pub fn smart_query(media: &SearchMedia, o: &SmartSearchOptions, syntax: QuerySyntax) -> SmartQuery {
    let n = if o.batch { 0 } else { o.episode_number };
    let join = |parts: &[&str]| {
        let parts = parts.iter().filter(|p| !p.is_empty()).copied();
        parts.collect::<Vec<_>>().join(" ")
    };
    let typed = sanitize_for_search(&o.query);
    let absolute = (media.absolute_season_offset > 0 && n > 0)
        .then(|| pad_episode(n + media.absolute_season_offset));
    let number = if n > 0 { pad_episode(n) } else { String::new() };

    if syntax == QuerySyntax::NekoBt {
        // One title as plain words (all required), so no OR group is needed. The base title
        // also drops season words, which the site would otherwise require literally.
        let base = sanitize_for_search(&base_title(&media.romaji_title));
        let title = if typed.is_empty() { &base } else { &typed };
        return SmartQuery {
            main: join(&[title, &number]),
            also: None,
            fallback: absolute.map(|abs| join(&[&base, &abs])),
        };
    }

    let own = media.main_titles();
    let (season, part) = (media.season(), media.part());
    let titles = if typed.is_empty() {
        let mut titles = search_titles(media, season);
        if syntax == QuerySyntax::AnimeTosho {
            for t in titles.iter_mut().filter(|t| is_short_phrase(t, media)) {
                *t = format!("\"{t}\"");
            }
        }
        any_of(&titles)
    } else {
        typed.clone()
    };
    // What the user typed says which season it is.
    let which = if !typed.is_empty() {
        String::new()
    } else if season > 1 {
        season_words(season, &own)
    } else if part > 1 {
        part_words(part)
    } else {
        String::new()
    };
    if n == 0 {
        let batch = if o.batch {
            "(batch|complete|BD|BluRay|BDRip)"
        } else {
            ""
        };
        return SmartQuery {
            main: join(&[&titles, &which, batch]),
            ..Default::default()
        };
    }

    let common = |n: &str| COMMON_NUMBERS.iter().any(|c| c.starts_with(n));
    let mut forms: Vec<String> = Vec::new();
    let mut add = |f: String| {
        if !forms.contains(&f) {
            forms.push(f);
        }
    };
    // "- 10", for a number that finds too much by itself.
    let mut phrase = None;
    let mut coded = vec![(season.max(1), n)];
    coded.extend(media.tvdb_episode);
    for (season, n) in coded {
        let n = pad_episode(n);
        add(format!("S{season:02}E{n}"));
        add(format!("S{season}E{n}"));
    }
    let bare = if which.is_empty() {
        [Some(&number), absolute.as_ref()]
    } else {
        // The season next to the number keeps out the rest.
        add(format!(
            "{which} {}",
            any_of(&[number.clone(), format!("E{number}")])
        ));
        [None, absolute.as_ref()]
    };
    // "17" is in every "S17E.." too.
    let in_season = |n: &str| media.tvdb_episode.is_some_and(|(s, _)| pad_episode(s) == n);
    for n in bare.into_iter().flatten() {
        if phrase.is_none() && (common(n) || in_season(n)) {
            phrase = Some(format!("\"- {n}\""));
        } else {
            add(n.clone());
        }
        add(format!("E{n}"));
    }
    // A site gives 75 results at most, and the newer season would take most of them.
    let first = typed.is_empty()
        && season <= 1
        && part <= 1
        && !media.prequel
        && media.tvdb_episode.is_none_or(|(s, _)| s == 1);
    let not = if first {
        r#"-S02 -S2 -"2nd Season" -"Season 2""#
    } else {
        ""
    };
    SmartQuery {
        main: join(&[&titles, &any_of(&forms), not]),
        also: phrase.map(|p| join(&[&titles, &p, not])),
        fallback: None,
    }
}

/// The NekoBT query for the English title. Releases there often carry only one of the two
/// titles, and without OR each needs a search of its own. `None` when it would ask the same.
pub fn nekobt_english_query(media: &SearchMedia, o: &SmartSearchOptions) -> Option<String> {
    let english = SearchMedia {
        romaji_title: media.english_title.clone()?,
        ..media.clone()
    };
    let query = |m| smart_query(m, o, QuerySyntax::NekoBt).main;
    Some(query(&english)).filter(|q| *q != query(media))
}

/// Nyaa search URL (category Anime - English-translated, no filter).
pub fn nyaa_url(query: &str) -> String {
    format!(
        "https://nyaa.si/?page=rss&c=1_2&f=0&q={}",
        url_encode(query)
    )
}

pub fn animetosho_url(query: &str) -> String {
    format!("{}?q={}", crate::feed::ANIMETOSHO_JSON, url_encode(query))
}

/// The releases AnimeTosho files under an AniDB episode, whatever number their names use.
pub fn animetosho_episode_url(anidb_episode: u32) -> String {
    format!("{}?eid={anidb_episode}", crate::feed::ANIMETOSHO_JSON)
}

pub fn nekobt_url(query: &str) -> String {
    format!("{}&q={}", crate::feed::NEKOBT_FEED, url_encode(query))
}

/// The releases NekoBT files under a TVDB series, named after one episode. The site ignores
/// Torznab's `season` and `ep`, so the episode is a search word.
pub fn nekobt_episode_url((series, season, episode): (u32, u32, u32)) -> String {
    format!(
        "{}&tvdbid={series}&q=S{season:02}E{episode:02}",
        crate::feed::NEKOBT_FEED.replace("t=search", "t=tvsearch")
    )
}

/// Item `extra` key of a result the site files under the episode asked for; the value is its
/// number. Seiton sets it, never a feed.
pub const FOUND_BY_EPISODE_ID: &str = "seiton:episode";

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
    /// Its name says it is another episode or season than the one asked for.
    #[serde(default)]
    pub other: bool,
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
    // The copy that stays can be from a source that does not know the episode.
    let by_id: HashMap<String, String> = all
        .iter()
        .filter_map(|t| {
            let episode = t.item.extra.get(FOUND_BY_EPISODE_ID)?;
            Some((t.info_hash.to_ascii_lowercase(), episode.clone()))
        })
        .collect();
    all.sort_by_key(|t| !t.is_best_release);
    let mut seen = HashSet::new();
    all.retain(|t| seen.insert(t.info_hash.to_ascii_lowercase()));
    for t in &mut all {
        if let Some(episode) = by_id.get(&t.info_hash.to_ascii_lowercase()) {
            t.item
                .extra
                .insert(FOUND_BY_EPISODE_ID.into(), episode.clone());
        }
    }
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
    /// First and last episode inside, in this anime's own numbers, when the release was
    /// identified as this anime.
    pub range: Option<(u32, u32)>,
    /// Exact sorted, deduplicated episodes inside when known from the `.torrent` file list.
    /// When non-empty, wins over `range` and `episode`.
    #[serde(default)]
    pub episodes: Vec<u32>,
}

/// Whether a release with the episodes `range` is episode `n`, by itself or in a double episode
/// ("01-02").
pub fn is_episode((first, last): (u32, u32), n: u32) -> bool {
    (first..=last).contains(&n) && last - first <= 1
}

/// Format sorted, deduplicated episode numbers as a compact badge label: `"Ep 5"`, `"Ep 1–24"`,
/// `"Ep 1–12, 14"`. Returns `None` when empty.
pub fn format_episodes(eps: &[u32]) -> Option<String> {
    if eps.is_empty() {
        return None;
    }
    let mut sorted = eps.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for ep in sorted {
        match runs.last_mut() {
            Some((_, end)) if ep == *end + 1 => *end = ep,
            _ => runs.push((ep, ep)),
        }
    }
    let fmt_run = |(a, b): (u32, u32)| {
        if a == b {
            a.to_string()
        } else {
            format!("{a}\u{2013}{b}")
        }
    };
    if runs.len() <= 3 {
        let joined = runs.into_iter().map(fmt_run).collect::<Vec<_>>().join(", ");
        Some(format!("Ep {joined}"))
    } else {
        Some(format!(
            "Ep {}, \u{2026}, {}",
            fmt_run(runs[0]),
            fmt_run(*runs.last().unwrap())
        ))
    }
}

impl TorrentPreview {
    /// Episodes known to belong to this anime (from the `.torrent` file list, else the title
    /// `range`). Empty while unknown.
    pub fn known_episodes(&self) -> Vec<u32> {
        if !self.episodes.is_empty() {
            return self.episodes.clone();
        }
        self.range
            // A batch with one number: the rest of what it holds is unknown.
            .filter(|(first, last)| !self.torrent.is_batch || first < last)
            .map(|(first, last)| (first..=last).collect())
            .unwrap_or_default()
    }

    /// Episodes to display in the row's badge: file list, else identified range, else single
    /// parsed episode from the title.
    pub fn badge_episodes(&self) -> Vec<u32> {
        let known = self.known_episodes();
        if !known.is_empty() {
            return known;
        }
        if !self.torrent.is_batch
            && let Some(ep) = self.episode
        {
            return vec![ep];
        }
        Vec::new()
    }

    /// Every episode inside is in `available`. False while that is unknown: `episode` can be the
    /// number of another season, so only `episodes` or `range` counts.
    pub fn all_in(&self, available: &[u32]) -> bool {
        let known = self.known_episodes();
        !known.is_empty() && known.iter().all(|n| available.contains(n))
    }

    /// Whether inspecting the `.torrent` file list can improve this row's episodes or batch flag.
    /// Magnets, single-episode results found by episode id, and single clear title episodes do
    /// not need a `.torrent` fetch.
    pub fn needs_file_inspection(&self) -> bool {
        let t = &self.torrent;
        if t.item.link.is_empty() || t.item.link.starts_with("magnet:") {
            return false;
        }
        if !self.episodes.is_empty() {
            return false;
        }
        // A result found by episode id with a single episode needs no .torrent read.
        if t.item.extra.contains_key(FOUND_BY_EPISODE_ID) && !t.is_batch && self.episode.is_some() {
            return false;
        }
        t.is_batch || self.episode.is_none() || self.range.is_some_and(|(a, b)| a < b)
    }

    /// Replace title-derived episode information with the result of reading the `.torrent`'s
    /// file list. File names win over the title.
    pub fn apply_file_episodes(&mut self, mut episodes: Vec<u32>, video_count: usize, wanted: u32) {
        episodes.sort_unstable();
        episodes.dedup();
        if episodes.is_empty() {
            self.episodes.clear();
            self.range = None;
            self.episode = None;
            self.torrent.is_batch = video_count > 1;
            if video_count == 0 {
                self.torrent.confirmed = false;
            }
            return;
        }
        let first = episodes[0];
        let last = *episodes.last().unwrap();
        let is_batch = episodes.len() > 1;
        self.torrent.is_batch = is_batch;
        self.range = Some((first, last));
        if is_batch {
            self.episode = None;
        } else {
            self.episode = Some(first);
            self.torrent.episode_number = i64::from(first);
        }
        // File names seldom say the season; the torrent's name did.
        self.torrent.confirmed = !self.torrent.other
            && (wanted == 0
                || (episodes.contains(&wanted) && (episodes.len() <= 2 && last - first <= 1)));
        self.episodes = episodes;
    }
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
            range: None,
            episodes: Vec::new(),
        };
    }
    if t.episode_number == -1 && parsed.episode_numbers.len() == 1 {
        t.episode_number = i64::from(parsed.episode_numbers[0]);
    }
    if t.confirmed && requested_episode > 0 {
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
        if requested_episode > 0 {
            if is_probably_same_episode(&parsed.episode_numbers, requested_episode, offset) {
                return TorrentPreview {
                    torrent: t,
                    episode: Some(requested_episode),
                    range: None,
                    episodes: Vec::new(),
                };
            }
            return TorrentPreview {
                torrent: t,
                episode: None,
                range: None,
                episodes: Vec::new(),
            };
        }
    }
    let ep = (t.episode_number > 0).then_some(t.episode_number as u32);
    TorrentPreview {
        torrent: t,
        episode: ep,
        range: None,
        episodes: Vec::new(),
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
    format!("m{media_id}-{}-{}-{}", o.query, o.episode_number, o.batch)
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

    // The same torrent on two sites: the kept copy still knows its episode (#460).
    #[test]
    fn merging_keeps_the_episode_a_site_knows() {
        let copy = |source: &str, episode: Option<&str>| {
            let mut t = ProviderTorrent {
                provider: source.into(),
                info_hash: "ab".into(),
                ..Default::default()
            };
            if let Some(e) = episode {
                t.item.extra.insert(FOUND_BY_EPISODE_ID.into(), e.into());
            }
            t
        };
        let lists = vec![
            vec![copy("nyaa", None)],
            vec![copy("animetosho", Some("5"))],
        ];
        let merged = merge_results(lists, &SearchMedia::default());
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].provider, "nyaa");
        assert_eq!(merged[0].item.extra[FOUND_BY_EPISODE_ID], "5");
    }

    #[test]
    fn query_builders() {
        assert_eq!(sanitize_for_search("Re:Zero (2nd) [x]"), "Re:Zero 2nd x");
        assert_eq!(
            clean_media_title("Steins;Gate 0 - Test (TV)"),
            "SteinsGate 0 Test TV"
        );
        assert_eq!(
            search_url("https://x/?q=%title%", "a b&c"),
            "https://x/?q=a%20b%26c"
        );
        assert_eq!(any_of(&["a"]), "(a)");
        assert_eq!(any_of(&["a b", "c"]), "((a b) | (c))");
        let ordinals: Vec<String> = [1, 2, 3, 4, 11, 12, 13, 21, 22].map(ordinal).into();
        assert_eq!(
            ordinals,
            [
                "1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st", "22nd"
            ]
        );
        assert_eq!(part_words(2), "((Part 2) | (Part II) | (Cour 2))");
        // The numeral is in no name of a show whose titles do not use it.
        let words = |title: &str| season_words(3, &[title.into()]);
        assert_eq!(
            words("Aoashi 3rd Season"),
            "((S03) | (S3) | (Season 3) | (3rd Season))"
        );
        assert!(words("Mushoku Tensei III: Isekai").ends_with(" | (III))"));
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

    fn ep(n: u32) -> SmartSearchOptions {
        SmartSearchOptions {
            episode_number: n,
            ..Default::default()
        }
    }

    fn batch() -> SmartSearchOptions {
        SmartSearchOptions {
            batch: true,
            ..Default::default()
        }
    }

    fn mushoku_s3() -> SearchMedia {
        SearchMedia {
            romaji_title: "Mushoku Tensei III: Isekai Ittara Honki Dasu".into(),
            english_title: Some("Mushoku Tensei: Jobless Reincarnation Season 3".into()),
            episode_count: 13,
            current_episode_count: 13,
            ..media()
        }
    }

    const NOT_THE_SECOND: &str = r#"-S02 -S2 -"2nd Season" -"Season 2""#;

    /// The exact strings sent to Nyaa. Every form here was checked against nyaa.si.
    #[test]
    fn smart_queries_nyaa() {
        let ask = |m: &SearchMedia, o: &SmartSearchOptions| smart_query(m, o, QuerySyntax::Nyaa);
        let only = |main: &str| SmartQuery {
            main: main.into(),
            ..Default::default()
        };
        assert_eq!(
            ask(&media(), &ep(5)),
            only(&format!(
                "(sousou frieren) ((S01E05) | (S1E05) | (05) | (E05)) {NOT_THE_SECOND}"
            ))
        );
        assert_eq!(
            ask(&media(), &batch()),
            only("(sousou frieren) (batch|complete|BD|BluRay|BDRip)")
        );
        assert_eq!(ask(&media(), &ep(0)), only("(sousou frieren)"));
        // The title before the subtitle finds what the entire ones do.
        assert_eq!(
            ask(&mushoku_s3(), &ep(13)),
            only(
                "(mushoku tensei) ((S03E13) | (S3E13) | \
                 (((S03) | (S3) | (Season 3) | (3rd Season) | (III)) ((13) | (E13))))"
            )
        );
        // A typed query replaces the title, and the season with it.
        let typed = SmartSearchOptions {
            query: "Frieren (TV)".into(),
            ..ep(5)
        };
        assert_eq!(
            ask(&media(), &typed),
            only("Frieren TV ((S01E05) | (S1E05) | (05) | (E05))")
        );
        // Both titles when neither finds what the other does.
        let mut m = media();
        m.english_title = Some("Demon Slayer".into());
        assert!(
            ask(&m, &ep(5))
                .main
                .starts_with("((sousou frieren) | (demon slayer)) ")
        );
        // `10` is the start of every `1080p`: "- 10" is asked by itself.
        assert_eq!(
            ask(&media(), &ep(10)),
            SmartQuery {
                main: format!("(sousou frieren) ((S01E10) | (S1E10) | (E10)) {NOT_THE_SECOND}"),
                also: Some(format!("(sousou frieren) \"- 10\" {NOT_THE_SECOND}")),
                fallback: None,
            }
        );
        // TVDB's season 17 is in the name of all its episodes, and one show can be many seasons
        // there: "One Piece S22E32".
        let bleach = SearchMedia {
            absolute_season_offset: 13,
            prequel: true,
            tvdb_episode: Some((17, 17)),
            ..media()
        };
        let q = ask(&bleach, &ep(4));
        assert!(!q.main.contains("(17)") && !q.main.contains("-S2"), "{q:?}");
        assert_eq!(q.also.as_deref(), Some("(sousou frieren) \"- 17\""));
    }

    /// A later season: every way AniList and the names write it, and the number counted through
    /// all seasons.
    #[test]
    fn a_later_season_is_searched_for_in_every_form() {
        let ask = |m: &SearchMedia, n| smart_query(m, &ep(n), QuerySyntax::Nyaa);
        let titled = |romaji: &str| SearchMedia {
            romaji_title: romaji.into(),
            earlier: ["Aoashi", "Ao Ashi", "AA"].map(String::from).into(),
            absolute_season_offset: 24,
            ..media()
        };
        let forms = "((S02E12) | (S2E12) | \
                     (((S02) | (S2) | (Season 2) | (2nd Season)) ((12) | (E12))) | (36) | (E36))";
        for romaji in [
            "Aoashi 2nd Season",
            "Aoashi Season 2",
            "Aoashi Second Season",
            "Aoashi 2",
        ] {
            assert_eq!(
                ask(&titled(romaji), 12).main,
                format!("((aoashi) | (ao ashi)) {forms}"),
                "{romaji}"
            );
        }
        // Short words are inside many others, and AnimeTosho finds them there.
        let tosho = QuerySyntax::for_provider("animetosho");
        let q = smart_query(&titled("Aoashi 2nd Season"), &ep(12), tosho);
        assert_eq!(q.main, format!("((aoashi) | (\"ao ashi\")) {forms}"));
        let q = ask(&titled("Aoashi 2nd Season"), 24);
        assert!(
            !q.main.contains("(48)") && q.main.contains("(E48)"),
            "{q:?}"
        );
        assert_eq!(q.also.as_deref(), Some("((aoashi) | (ao ashi)) \"- 48\""));
        // Split over two parts: the site counts on.
        let mut part = titled("Aoashi Season 2 Part 2");
        part.tvdb_episode = Some((2, 24));
        assert!(ask(&part, 12).main.contains("(S02E24) | (S2E24)"));
        let mut first = titled("Aoashi Part 2");
        first.absolute_season_offset = 0;
        assert_eq!(
            smart_query(&first, &batch(), QuerySyntax::Nyaa).main,
            "((aoashi) | (ao ashi)) ((Part 2) | (Part II) | (Cour 2)) \
             (batch|complete|BD|BluRay|BDRip)"
        );
        // A title as short as this one finds everything: the other stays too.
        let k = SearchMedia {
            romaji_title: "K".into(),
            english_title: Some("K Project".into()),
            ..media()
        };
        assert!(ask(&k, 1).main.starts_with("((k) | (k project)) "));
    }

    /// The exact strings sent to NekoBT, checked against nekobt.to: no OR groups at all, since
    /// it reads `(a|b)` as "a and b".
    #[test]
    fn smart_queries_nekobt() {
        let neko = QuerySyntax::for_provider("nekobt");
        assert_eq!(neko, QuerySyntax::NekoBt);
        assert_eq!(QuerySyntax::for_provider("nyaa"), QuerySyntax::Nyaa);
        let m = SearchMedia {
            english_title: Some("Frieren: Beyond Journey's End".into()),
            ..media()
        };
        assert_eq!(smart_query(&m, &ep(5), neko).main, "sousou frieren 05");
        assert_eq!(smart_query(&m, &batch(), neko).main, "sousou frieren");
        assert_eq!(
            nekobt_english_query(&m, &ep(5)).as_deref(),
            Some("frieren beyond journey end 05")
        );
        // Nothing to add: no other title, or the user typed what to look for.
        let same = SearchMedia {
            english_title: Some(m.romaji_title.clone()),
            ..media()
        };
        assert_eq!(nekobt_english_query(&same, &ep(5)), None);
        let typed = SmartSearchOptions {
            query: "Frieren".into(),
            ..ep(5)
        };
        assert_eq!(nekobt_english_query(&m, &typed), None);
        assert_eq!(smart_query(&m, &typed, neko).main, "Frieren 05");
        assert_eq!(
            smart_query(&mushoku_s3(), &ep(13), neko).main,
            "mushoku tensei isekai ittara honki dasu 13"
        );
        let mut offset = media();
        offset.absolute_season_offset = 12;
        assert_eq!(
            smart_query(&offset, &ep(1), neko).fallback.as_deref(),
            Some("sousou frieren 13")
        );
        for o in [ep(5), batch()] {
            for m in [media(), mushoku_s3()] {
                let q = smart_query(&m, &o, neko).main;
                assert!(!q.contains(['(', '|', '"']), "{q}");
            }
        }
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
    fn on_disk_only_when_every_episode_is_known_and_there() {
        let p = |is_batch, episode, range| TorrentPreview {
            torrent: ProviderTorrent {
                is_batch,
                ..Default::default()
            },
            episode,
            range,
            episodes: Vec::new(),
        };
        let disk = [1, 2, 3];
        assert!(p(false, None, Some((2, 2))).all_in(&disk));
        assert!(!p(false, None, Some((4, 4))).all_in(&disk));
        // Season 1's "- 03" in a search for season 2: not identified as this anime.
        assert!(!p(false, Some(3), None).all_in(&disk));
        // Season 2's "- 15", which is its episode 3.
        assert!(p(false, Some(15), Some((3, 3))).all_in(&disk));
        assert!(p(true, None, Some((1, 3))).all_in(&disk));
        assert!(!p(true, None, Some((1, 4))).all_in(&disk));
        // Unknown contents.
        assert!(!p(true, None, None).all_in(&disk));
        assert!(!p(true, None, Some((3, 3))).all_in(&disk));
        assert!(!p(false, None, None).all_in(&disk));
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

    #[test]
    fn format_episodes_ranges_and_gaps() {
        assert_eq!(format_episodes(&[]), None);
        assert_eq!(format_episodes(&[5]), Some("Ep 5".into()));
        assert_eq!(
            format_episodes(&(1..=24).collect::<Vec<_>>()),
            Some("Ep 1\u{2013}24".into())
        );
        let mut with_gap: Vec<u32> = (1..=12).collect();
        with_gap.push(14);
        assert_eq!(
            format_episodes(&with_gap),
            Some("Ep 1\u{2013}12, 14".into())
        );
        assert_eq!(
            format_episodes(&[1, 2, 4, 5, 7, 8, 10, 11]),
            Some("Ep 1\u{2013}2, \u{2026}, 10\u{2013}11".into())
        );
    }

    #[test]
    fn apply_file_episodes_wins_over_title_and_updates_flags() {
        let mut p = TorrentPreview {
            torrent: ProviderTorrent {
                name: "[G] Show (01-12)".into(),
                is_batch: true,
                confirmed: false,
                item: TorrentItem {
                    link: "https://example.test/1.torrent".into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            episode: None,
            range: Some((1, 12)),
            episodes: Vec::new(),
        };
        assert!(p.needs_file_inspection());
        assert_eq!(
            format_episodes(&p.badge_episodes()),
            Some("Ep 1\u{2013}12".into())
        );
        // Title says 1-12, files say 1-13 -> files win.
        p.apply_file_episodes((1..=13).collect(), 13, 0);
        assert!(p.torrent.is_batch);
        assert!(p.torrent.confirmed);
        assert_eq!(p.range, Some((1, 13)));
        assert_eq!(p.episodes, (1..=13).collect::<Vec<_>>());
        assert_eq!(
            format_episodes(&p.badge_episodes()),
            Some("Ep 1\u{2013}13".into())
        );
        assert!(!p.all_in(&(1..=12).collect::<Vec<_>>()));
        assert!(p.all_in(&(1..=13).collect::<Vec<_>>()));
        assert!(!p.needs_file_inspection());

        // Single episode with extras -> is_batch flips to false, confirmed when matching wanted.
        p.apply_file_episodes(vec![5], 1, 5);
        assert!(!p.torrent.is_batch);
        assert!(p.torrent.confirmed);
        assert_eq!(p.episode, Some(5));
        assert_eq!(p.range, Some((5, 5)));

        // Unnumbered multi-video -> keeps is_batch = true, no known episodes.
        p.apply_file_episodes(Vec::new(), 3, 0);
        assert!(p.torrent.is_batch);
        assert!(p.badge_episodes().is_empty());

        // Single episode found by id needs no .torrent read.
        let mut by_id = TorrentPreview {
            torrent: ProviderTorrent {
                is_batch: false,
                confirmed: true,
                item: TorrentItem {
                    link: "https://example.test/2.torrent".into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            episode: Some(12),
            range: Some((12, 12)),
            episodes: Vec::new(),
        };
        by_id
            .torrent
            .item
            .extra
            .insert(FOUND_BY_EPISODE_ID.into(), "12".into());
        assert!(!by_id.needs_file_inspection());
    }
}
