//! The examine pipeline (TOR-02, section 7): parse, identify, categorize, mark new episodes, run
//! two filter passes, apply the archive and sort by state. Pure and re-runnable on cached
//! items.

use crate::automatic::Rank;
use crate::filter::{EvalCtx, Filter, rank_filters, run_filters};
use crate::model::{
    AnimeLookup, ArchiveLookup, Decision, ExaminedItem, FilterTrace, ItemState, MediaId,
    ParsedRelease, TorrentCategory, TorrentItem,
};
use seiton_core::{Anime, AnimeUserSettings, FuzzyDate};
use seiton_matching::{
    EpisodeData, Hydration, Hydrator, LocalFile, MatchMedia, Matcher, MediaContainer,
};
use std::collections::HashMap;
use std::sync::Mutex;

/// Anime types that are never episodes (7.4).
pub const INVALID_ANIME_TYPES: &[&str] = &[
    "OP", "ED", "NCOP", "NCED", "OPED", "OPENING", "ENDING", "PREVIEW", "PV", "CM", "SPOT", "LOGO",
    "MENU",
];
/// Valid video extensions (habari table).
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "3GP", "AVI", "DIVX", "FLV", "M2TS", "MKV", "MOV", "MP4", "MPG", "OGM", "RM", "RMVB", "TS",
    "WEBM", "WMV",
];

pub fn is_invalid_anime_type(t: &str) -> bool {
    INVALID_ANIME_TYPES
        .iter()
        .any(|x| x.eq_ignore_ascii_case(t.trim()))
}

pub fn is_valid_video_extension(e: &str) -> bool {
    (1..=4).contains(&e.len()) && VIDEO_EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e))
}

/// `GetTorrentCategory` (7.4) with D-5.
pub fn categorize(item: &TorrentItem, p: &ParsedRelease) -> TorrentCategory {
    if let Some(c) = item.hint_category
        && c != TorrentCategory::Anime
    {
        return c;
    }
    if item.feed_category.contains("Batch") {
        return TorrentCategory::Batch;
    }
    if !p.volume_numbers.is_empty()
        || p.release_information
            .iter()
            .any(|r| r.eq_ignore_ascii_case("batch"))
    {
        return TorrentCategory::Batch;
    }
    if p.release_information
        .iter()
        .any(|r| r.eq_ignore_ascii_case("complete"))
        && p.episode_numbers.len() != 1
    {
        return TorrentCategory::Batch;
    }
    // habari does not always report "NCOP1" as an anime type; Seanime's NC patterns cover it.
    if p.anime_type.iter().any(|t| is_invalid_anime_type(t))
        || seiton_matching::value_contains_nc(&item.title)
    {
        return TorrentCategory::Other;
    }
    if p.is_episode_range() {
        return TorrentCategory::Batch;
    }
    // habari only knows video extensions; take a trailing ".flac"-style suffix too.
    let ext = if p.file_extension.is_empty() {
        item.title
            .rsplit_once('.')
            .map(|(_, e)| e)
            .filter(|e| {
                (2..=4).contains(&e.len())
                    && e.chars().all(|c| c.is_ascii_alphanumeric())
                    && e.chars().any(|c| c.is_ascii_alphabetic())
            })
            .unwrap_or("")
    } else {
        p.file_extension.as_str()
    };
    if !ext.is_empty() && !is_valid_video_extension(ext) {
        return TorrentCategory::Other;
    }
    TorrentCategory::Anime
}

/// Result of identifying a release (7.3).
#[derive(Clone, Debug, PartialEq)]
pub struct Identification {
    pub media_id: MediaId,
    /// Relative episode range after redirect (None for numberless batches).
    pub episode: Option<(u32, u32)>,
    pub confidence: f64,
    pub redirected: bool,
}

/// Identifies a parsed release against the user's anime (implemented with `seiton-matching`).
pub trait ReleaseIdentifier: Send + Sync {
    fn identify(&self, parsed: &ParsedRelease, title: &str) -> Option<Identification>;
}

/// Identifies nothing (fresh install).
#[derive(Clone, Copy, Debug, Default)]
pub struct NoIdentifier;

impl ReleaseIdentifier for NoIdentifier {
    fn identify(&self, _: &ParsedRelease, _: &str) -> Option<Identification> {
        None
    }
}

/// [`ReleaseIdentifier`] over Seanime's matcher + hydrator with Taiga's validation.
pub struct MatchingIdentifier {
    container: MediaContainer,
    data: Box<dyn EpisodeData + Send + Sync>,
    start_dates: HashMap<MediaId, FuzzyDate>,
    today_days: i64,
    cache: Mutex<HashMap<String, Option<Identification>>>,
}

const CACHE_CAP: usize = 4096;
const MAX_CANDIDATES: usize = 3;

impl MatchingIdentifier {
    /// `pool` in priority order (list first, then cached airing anime, then relations).
    pub fn new(
        pool: &[(Anime, Option<AnimeUserSettings>)],
        data: Box<dyn EpisodeData + Send + Sync>,
        today: FuzzyDate,
    ) -> Self {
        let container = MediaContainer::new(
            pool.iter()
                .map(|(a, u)| MatchMedia::from_anime(a, u.as_ref())),
        );
        MatchingIdentifier {
            container,
            data,
            start_dates: pool.iter().map(|(a, _)| (a.id, a.start_date)).collect(),
            today_days: today.to_days().unwrap_or(i64::MAX / 2),
            cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn len(&self) -> usize {
        self.container.len()
    }
    pub fn is_empty(&self) -> bool {
        self.container.is_empty()
    }

    fn not_aired(&self, id: MediaId) -> bool {
        let Some(d) = self.start_dates.get(&id) else {
            return false;
        };
        if d.year == 0 {
            return false;
        }
        let full = FuzzyDate::new(d.year, d.month.max(1), d.day.max(1));
        full.to_days()
            .is_some_and(|days| days > self.today_days + 1)
    }

    fn validate(
        &self,
        parsed: &ParsedRelease,
        lf: &LocalFile,
        media: &MatchMedia,
    ) -> Option<Identification> {
        if self.not_aired(media.id) {
            return None;
        }
        let ok = |episode, redirected| {
            Some(Identification {
                media_id: media.id,
                episode,
                confidence: 0.0,
                redirected,
            })
        };
        if parsed.episode_numbers.is_empty() {
            if media.episodes == Some(1) {
                return ok(Some((1, 1)), false);
            }
            if parsed.file_extension.is_empty() || media.episodes.is_none() {
                return ok(None, false);
            }
            return None;
        }
        let (low, high) = parsed.episode_range();
        if high == 0 {
            return ok(Some((0, 0)), false);
        }
        match media.episodes {
            None => return ok(Some((low, high)), false),
            Some(c) if c == 0 || high <= c => return ok(Some((low, high)), false),
            _ => {}
        }
        // allow_sequels: absolute -> relative through the mapping / media tree.
        let mut f = lf.clone();
        f.parsed.episode = high.to_string();
        f.parsed.episode_range.clear();
        f.media_id = Some(media.id);
        let h = Hydrator::new(&self.container, self.data.as_ref()).hydrate_file(&mut f);
        if h != Hydration::Normalized || f.metadata.episode < 1 {
            return None;
        }
        let rel = f.metadata.episode as u32;
        let offset = high - rel;
        let low_rel = if low > offset { low - offset } else { rel };
        Some(Identification {
            media_id: f.media_id.unwrap_or(media.id),
            episode: Some((low_rel.min(rel), rel)),
            confidence: 0.0,
            redirected: true,
        })
    }

    fn identify_uncached(&self, parsed: &ParsedRelease, title: &str) -> Option<Identification> {
        if self.container.is_empty() || parsed.anime_type.iter().any(|t| is_invalid_anime_type(t)) {
            return None;
        }
        let lf = LocalFile::from_parts(title, title, &[] as &[&str]);
        if lf.is_probably_nc() {
            return None;
        }
        let matcher = Matcher::new(&self.container);
        let mut excluded = Vec::new();
        for _ in 0..MAX_CANDIDATES {
            let outcome = matcher.match_file_excluding(&lf, &excluded);
            let id = outcome.media_id?;
            let media = self.container.get(id)?;
            if let Some(mut ident) = self.validate(parsed, &lf, media) {
                ident.confidence = outcome.score;
                return Some(ident);
            }
            excluded.push(id);
        }
        None
    }
}

impl ReleaseIdentifier for MatchingIdentifier {
    fn identify(&self, parsed: &ParsedRelease, title: &str) -> Option<Identification> {
        if let Ok(c) = self.cache.lock()
            && let Some(hit) = c.get(title)
        {
            return hit.clone();
        }
        let r = self.identify_uncached(parsed, title);
        if let Ok(mut c) = self.cache.lock() {
            if c.len() >= CACHE_CAP {
                c.clear();
            }
            c.insert(title.to_string(), r.clone());
        }
        r
    }
}

/// Everything examine needs besides the items.
pub struct ExamineContext<'a> {
    pub anime: &'a dyn AnimeLookup,
    pub identifier: &'a dyn ReleaseIdentifier,
    pub filters: &'a [Filter],
    pub filters_enabled: bool,
    pub archive: &'a dyn ArchiveLookup,
    pub debug_trace: bool,
    /// AniList user name for `%user%`.
    pub user: &'a str,
}

/// Steps 1-5 for one item.
pub fn examine_item(item: &TorrentItem, ctx: &ExamineContext<'_>) -> ExaminedItem {
    let parsed = ParsedRelease::parse(&item.title);
    let ident = ctx.identifier.identify(&parsed, &item.title);
    let category = categorize(item, &parsed);
    ExaminedItem {
        item: item.clone(),
        media_id: ident.as_ref().map(|i| i.media_id),
        episode: ident.and_then(|i| i.episode),
        parsed,
        category,
        new_episode: false,
        state: ItemState::Blank,
        trace: Vec::new(),
        decision: None,
    }
}

/// The full pipeline (7.2).
pub fn examine(items: &[TorrentItem], ctx: &ExamineContext<'_>) -> Vec<ExaminedItem> {
    let mut feed: Vec<ExaminedItem> = items.iter().map(|i| examine_item(i, ctx)).collect();
    refilter(&mut feed, ctx);
    feed
}

/// Steps 6-10 on already identified items (re-examine after filter/list/archive changes).
pub fn refilter(feed: &mut [ExaminedItem], ctx: &ExamineContext<'_>) {
    for it in feed.iter_mut() {
        it.state = ItemState::Blank;
        it.trace.clear();
        it.decision = None;
        it.new_episode = it
            .media_id
            .and_then(|id| ctx.anime.anime(id))
            .is_some_and(|a| it.episode_range().1 > a.last_watched);
    }
    let ectx = EvalCtx {
        lookup: ctx.anime,
        user: ctx.user,
    };
    if ctx.filters_enabled {
        run_filters(feed, ctx.filters, false, &ectx, ctx.debug_trace);
        run_filters(feed, ctx.filters, true, &ectx, ctx.debug_trace);
    }
    filter_archived(feed, ctx.archive, ctx.debug_trace);
    select_one_per_episode(feed, ctx.filters, &ectx, ctx.debug_trace);
    feed.sort_by_key(|i| i.state.priority());
}

/// `FilterArchived` (7.7) + D-15.
pub fn filter_archived(feed: &mut [ExaminedItem], archive: &dyn ArchiveLookup, trace: bool) {
    for it in feed.iter_mut() {
        if it.state.is_discarded() {
            continue;
        }
        let hit = archive.contains(&it.item.title)
            || it
                .item
                .info_hash
                .as_deref()
                .is_some_and(|h| archive.contains_hash(h));
        if hit {
            it.state = ItemState::DiscardedNormal;
            it.decision = Some(Decision::Archived);
            if trace {
                it.trace.push(FilterTrace {
                    filter_id: 0,
                    filter_name: String::new(),
                    matched: true,
                    resulting_state: it.state,
                    note: "Archived".into(),
                });
            }
        }
    }
}

/// Keep one selected release per episode (7.7a): prefer filters only compare releases of the
/// same group (8.7), so other groups' releases of an episode stayed selected next to it. The one
/// matching the most prefer filters stays selected, then the best by the Rank filters in list
/// order (#194), then the one with the most seeders (feed order breaks ties); the others go back
/// to unchecked. Items without an episode number are left alone, and a batch only groups with
/// releases of the same range.
pub fn select_one_per_episode(
    feed: &mut [ExaminedItem],
    filters: &[Filter],
    ctx: &EvalCtx<'_>,
    trace: bool,
) {
    // (media id, else lowercased parsed title; episode range)
    type EpisodeKey = (Result<MediaId, String>, (u32, u32));
    let key = |it: &ExaminedItem| -> Option<EpisodeKey> {
        let range = it.episode_range();
        if it.state != ItemState::Selected || range.1 == 0 {
            return None;
        }
        let ident = match it.media_id {
            Some(m) if m.0 > 0 => Ok(m),
            _ => Err(it.parsed.title.to_ascii_lowercase()),
        };
        Some((ident, range))
    };
    let ranks: Vec<Option<Rank>> = feed
        .iter()
        .map(|it| key(it).map(|_| Rank::of(filters, it, ctx)))
        .collect();
    let mut best: HashMap<EpisodeKey, usize> = HashMap::new();
    for (i, it) in feed.iter().enumerate() {
        let (Some(k), Some(rank)) = (key(it), &ranks[i]) else {
            continue;
        };
        best.entry(k)
            .and_modify(|b| {
                if ranks[*b].as_ref().is_some_and(|r| rank > r) {
                    *b = i;
                }
            })
            .or_insert(i);
    }
    let rankers: Vec<&Filter> = rank_filters(filters).collect();
    for i in 0..feed.len() {
        let Some(k) = key(&feed[i]) else {
            continue;
        };
        let Some(&winner) = best.get(&k).filter(|&&w| w != i) else {
            continue;
        };
        let (Some(rank), Some(win)) = (&ranks[i], &ranks[winner]) else {
            continue;
        };
        let by = win
            .deciding_filter(rank)
            .and_then(|n| rankers.get(n).map(|f| (n, *f)));
        let it = &mut feed[i];
        it.state = ItemState::Blank;
        it.decision = Some(match by {
            Some((_, f)) => Decision::RankedLower {
                id: f.id,
                name: f.name.clone(),
            },
            None => Decision::OtherRelease,
        });
        if trace {
            let (filter_id, filter_name, note) = match by {
                Some((n, f)) => {
                    let show = |r: &Rank| {
                        r.values
                            .get(n)
                            .copied()
                            .flatten()
                            .map_or_else(|| "none".to_string(), |v| v.abs().to_string())
                    };
                    (
                        f.id,
                        f.name.clone(),
                        format!(
                            "Another release of this episode ranks higher by {}: {} over {}",
                            f.rank.element.label().to_lowercase(),
                            show(win),
                            show(rank)
                        ),
                    )
                }
                None => (
                    0,
                    String::new(),
                    "Another release of this episode is selected".into(),
                ),
            };
            it.trace.push(FilterTrace {
                filter_id,
                filter_name,
                matched: true,
                resulting_state: it.state,
                note,
            });
        }
    }
}

/// Restore session marks (7.8): `true` = checked (Selected), `false` = unchecked.
pub fn apply_marks(feed: &mut [ExaminedItem], marks: &HashMap<String, bool>) {
    for it in feed.iter_mut() {
        if let Some(&m) = marks.get(&it.item.key) {
            if m {
                it.state = ItemState::Selected;
                it.decision = Some(Decision::Marked);
            } else if it.state == ItemState::Selected || it.state == ItemState::Blank {
                it.state = ItemState::DiscardedNormal;
                it.decision = Some(Decision::Marked);
            }
        }
    }
}

/// UI row title (9.3): anime title, else parsed title, else the raw title.
pub fn display_title(it: &ExaminedItem, lookup: &dyn AnimeLookup) -> String {
    if let Some(a) = it.media_id.and_then(|id| lookup.anime(id)) {
        return a.preferred_title.clone();
    }
    if !it.parsed.title.is_empty() {
        return it.parsed.title.clone();
    }
    it.item.title.clone()
}

/// UI group (9.2): unidentified items with an empty parsed title go to Other.
pub fn display_group(it: &ExaminedItem) -> TorrentCategory {
    if it.media_id.is_none() && it.parsed.title.is_empty() {
        TorrentCategory::Other
    } else {
        it.category
    }
}

/// Episode column text (9.3).
pub fn episode_text(it: &ExaminedItem) -> String {
    let p = &it.parsed;
    let range = |v: &[u32]| match (v.first(), v.last()) {
        (Some(a), Some(b)) if b > a => format!("{a}-{b}"),
        (Some(a), _) => a.to_string(),
        _ => String::new(),
    };
    let mut s = if !p.episode_numbers.is_empty() {
        let (a, b) = it.episode_range();
        if b > a {
            format!("{a}-{b}")
        } else {
            a.to_string()
        }
    } else if !p.volume_numbers.is_empty() {
        format!("Vol. {}", range(&p.volume_numbers))
    } else {
        String::new()
    };
    if p.release_version != 1 {
        s.push_str(&format!("v{}", p.release_version));
    }
    s
}

/// Video column text (9.3).
pub fn video_text(p: &ParsedRelease) -> String {
    let mut parts = Vec::new();
    let r = crate::util::normalize_video_resolution(&p.video_resolution);
    if !r.is_empty() {
        parts.push(r);
    }
    parts.extend(p.video_terms.iter().filter(|t| !t.is_empty()).cloned());
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::{
        Condition, DiscardOption, Element, FilterAction, MatchMode, Operator, RankOrder,
        default_filters, presets,
    };
    use crate::model::{AnimeView, ArchiveSet, MyStatus, SeriesStatus, SeriesType, SnapshotLookup};
    use std::collections::HashSet;

    /// Identifies "Show X" titles by their letter.
    struct ByTitle;
    impl ReleaseIdentifier for ByTitle {
        fn identify(&self, p: &ParsedRelease, _: &str) -> Option<Identification> {
            let id = match p.title.as_str() {
                "Show A" => 1,
                "Show B" => 2,
                "Show C" => 3,
                "Show D" => 4,
                _ => return None,
            };
            Some(Identification {
                media_id: MediaId(id),
                episode: Some(p.episode_range()).filter(|r| r.1 > 0),
                confidence: 1.0,
                redirected: false,
            })
        }
    }

    fn view(id: u32, title: &str, status: MyStatus, watched: u32) -> AnimeView {
        AnimeView {
            id: MediaId(id),
            preferred_title: title.into(),
            romaji_title: title.into(),
            my_status: status,
            airing_status: SeriesStatus::Airing,
            series_type: SeriesType::Tv,
            episode_count: Some(12),
            date_start: FuzzyDate::new(2024, 4, 6),
            last_watched: watched,
            ..Default::default()
        }
    }

    fn lookup() -> SnapshotLookup {
        let mut l = SnapshotLookup::default();
        let mut a = view(1, "Show A", MyStatus::Watching, 3);
        a.notes = "Foo bar".into();
        l.insert(a);
        l.insert(view(2, "Show B", MyStatus::PlanToWatch, 0));
        l.insert(view(3, "Show C", MyStatus::Dropped, 0));
        l.insert(view(4, "Show D", MyStatus::OnHold, 2));
        l.available.insert(MediaId(1), HashSet::from([1, 2]));
        l
    }

    fn item(title: &str) -> TorrentItem {
        TorrentItem {
            key: title.into(),
            source_id: "t".into(),
            title: title.into(),
            link: format!("https://x/{title}"),
            ..Default::default()
        }
    }

    fn run(
        titles: &[&str],
        filters: &[Filter],
        archive: &ArchiveSet,
        enabled: bool,
    ) -> Vec<ExaminedItem> {
        let l = lookup();
        let items: Vec<TorrentItem> = titles.iter().map(|t| item(t)).collect();
        let ctx = ExamineContext {
            anime: &l,
            identifier: &ByTitle,
            filters,
            filters_enabled: enabled,
            archive,
            debug_trace: true,
            user: "",
        };
        examine(&items, &ctx)
    }

    fn states(feed: &[ExaminedItem]) -> Vec<(String, ItemState)> {
        feed.iter()
            .map(|i| (i.item.title.clone(), i.state))
            .collect()
    }

    const S1: [&str; 8] = [
        "[SubsPlease] Show A - 04 (1080p)",
        "[Erai-raws] Show A - 04 (720p)",
        "[SubsPlease] Show A - 04 (720p)",
        "[SubsPlease] Show A - 03 (1080p)",
        "[SubsPlease] Show B - 01 (1080p)",
        "[SubsPlease] Show C - 07 (1080p)",
        "[Group] Unknown Show - 01 (1080p)",
        "[SubsPlease] Show D - 05 (1080p)",
    ];

    #[test]
    fn scenario_1_defaults() {
        use ItemState::*;
        let feed = run(&S1, &default_filters(), &ArchiveSet::default(), true);
        let expect = [
            (0, Selected),
            (4, Selected),
            (1, Blank),
            // A Rank filter since #194: ranked lower, not skipped.
            (2, Blank),
            (7, Blank),
            (3, DiscardedNormal),
            (5, DiscardedNormal),
            (6, DiscardedInactive),
        ];
        let want: Vec<(String, ItemState)> = expect
            .iter()
            .map(|(i, s)| (S1[*i].to_string(), *s))
            .collect();
        assert_eq!(states(&feed), want);
    }

    /// Examines `items` (title, seeders) with a Select-everything filter plus `extra`.
    fn examine_with(items: &[(&str, Option<u32>)], extra: Vec<Filter>) -> Vec<ExaminedItem> {
        let mut filters = vec![Filter {
            action: FilterAction::Select,
            conditions: vec![Condition::new(Element::FileTitle, Operator::NotEquals, "")],
            match_mode: MatchMode::Any,
            ..Filter::default()
        }];
        filters.extend(extra);
        let l = lookup();
        let items: Vec<TorrentItem> = items
            .iter()
            .map(|&(t, s)| TorrentItem {
                seeders: s,
                ..item(t)
            })
            .collect();
        let ctx = ExamineContext {
            anime: &l,
            identifier: &ByTitle,
            filters: &filters,
            filters_enabled: true,
            archive: &ArchiveSet::default(),
            debug_trace: true,
            user: "",
        };
        examine(&items, &ctx)
    }

    /// [`examine_with`], returning the selected titles.
    fn selected_with(items: &[(&str, Option<u32>)], extra: Vec<Filter>) -> Vec<String> {
        let feed = examine_with(items, extra);
        assert!(
            feed.iter()
                .filter(|i| i.state != ItemState::Selected)
                .all(|i| i.state == ItemState::Blank)
        );
        feed.iter()
            .filter(|i| i.state == ItemState::Selected)
            .map(|i| i.item.title.clone())
            .collect()
    }

    #[test]
    fn one_release_per_episode() {
        let items = [
            ("[ASW] Show A - 04 (1080p)", Some(345)),
            ("[SubsPlease] Show A - 04 (1080p)", Some(1212)),
            ("[Judas] Show A - 04 (1080p)", None),
            ("[SubsPlease] Show B - 01 (1080p)", None),
            ("[Group] Unknown Show - 02 (1080p)", None),
            ("[Other] Unknown Show - 02 (1080p)", Some(1)),
            ("[Group] Show A (1080p)", None),
            ("[Batch] Show A - 01-12 (1080p)", None),
        ];
        let t = |i: usize| items[i].0.to_string();
        // Most seeders per episode; no episode number and batches are not grouped.
        assert_eq!(
            selected_with(&items, vec![]),
            [t(1), t(3), t(5), t(6), t(7)]
        );
    }

    #[test]
    fn one_release_per_episode_follows_prefer_filters() {
        let high_res = preset("Prefer high-resolution files");
        let new_versions = preset("Prefer newer versions");
        let items = [
            ("[SubsPlease] Show A - 04 (720p)", Some(500)),
            ("[ASW] Show A - 04 (1080p)", Some(5)),
            ("[Erai-raws] Show B - 01 (1080p)", Some(500)),
            ("[Judas] Show B - 01v2 (1080p)", Some(5)),
        ];
        let t = |i: usize| items[i].0.to_string();
        assert_eq!(
            selected_with(&items, vec![high_res, new_versions]),
            [t(1), t(3)]
        );
        // Without prefer filters, seeders decide.
        assert_eq!(selected_with(&items, vec![]), [t(0), t(2)]);
    }

    fn preset(name: &str) -> Filter {
        presets()
            .into_iter()
            .find(|p| p.filter.name == name)
            .unwrap()
            .filter
    }

    /// #194: Rank filters order the selected releases of an episode by a number, in list order,
    /// after Prefer filters and before seeders.
    #[test]
    fn rank_filters_pick_the_best_value() {
        let high_res = preset("Prefer high-resolution files");
        let seeded = preset("Prefer well-seeded files");
        let items = [
            ("[ToonsHub] Show A - 07 (1080p)", Some(131)),
            ("[ToonsHub] Show A - 07 (2160p)", Some(53)),
            ("[Gecko] Show A - 07 (4K)", Some(60)),
            ("[Gecko] Show A - 07 (1080P)", Some(39)),
        ];
        let t = |i: usize| vec![items[i].0.to_string()];
        assert_eq!(selected_with(&items, vec![]), t(0));
        // 2160p and 4K tie on the resolution, so seeders decide.
        assert_eq!(selected_with(&items, vec![high_res.clone()]), t(2));
        // List order: seeders first.
        assert_eq!(
            selected_with(&items, vec![seeded.clone(), high_res.clone()]),
            t(0)
        );
        let mut low_res = high_res.clone();
        low_res.rank.order = RankOrder::Lower;
        // "1080P" counts as 1080 too; between the two 1080p releases seeders decide.
        assert_eq!(selected_with(&items, vec![low_res]), t(0));
        // Conditions limit what a Rank filter ranks: the rest comes last.
        let mut gecko = high_res.clone();
        gecko.conditions = vec![Condition::new(
            Element::EpisodeGroup,
            Operator::Equals,
            "Gecko",
        )];
        let gecko_1080 = [items[0], items[1], items[3]];
        assert_eq!(
            selected_with(&gecko_1080, vec![gecko]),
            vec![items[3].0.to_string()]
        );
        // A Prefer filter counts before any Rank filter.
        let v2 = [items[1], ("[Old] Show A - 07v2 (720p)", Some(1))];
        assert_eq!(
            selected_with(&v2, vec![high_res, preset("Prefer newer versions")]),
            vec![v2[1].0.to_string()]
        );
    }

    #[test]
    fn ranked_lower_names_the_deciding_filter() {
        let mut high_res = preset("Prefer high-resolution files");
        high_res.id = 7;
        let items = [
            ("[ToonsHub] Show A - 07 (1080p)", Some(131)),
            ("[ToonsHub] Show A - 07 (2160p)", Some(53)),
            ("[Gecko] Show A - 07 (2160p)", Some(5)),
        ];
        let feed = examine_with(&items, vec![high_res]);
        let get = |t: &str| feed.iter().find(|i| i.item.title == t).unwrap();
        assert_eq!(
            get(items[0].0).decision,
            Some(Decision::RankedLower {
                id: 7,
                name: "Prefer high-resolution files".into()
            })
        );
        let trace = get(items[0].0).trace.last().unwrap();
        assert!(trace.note.contains("2160 over 1080"), "{}", trace.note);
        // Same resolution: seeders decided, not the Rank filter.
        assert_eq!(get(items[2].0).decision, Some(Decision::OtherRelease));
    }

    #[test]
    fn scenario_2_strong_prefer() {
        let mut fs = default_filters();
        fs.push(Filter {
            name: "[Fansub] Show A".into(),
            action: FilterAction::Prefer,
            anime_ids: vec![MediaId(1)],
            conditions: vec![Condition::new(
                Element::EpisodeGroup,
                Operator::Equals,
                "Erai-raws",
            )],
            ..Filter::default()
        });
        let feed = run(&S1, &fs, &ArchiveSet::default(), true);
        let st = |t: &str| feed.iter().find(|i| i.item.title == t).unwrap().state;
        assert_eq!(st(S1[0]), ItemState::DiscardedNormal);
        assert_eq!(st(S1[1]), ItemState::Selected);
        assert_eq!(st(S1[2]), ItemState::DiscardedNormal);
        assert_eq!(st(S1[3]), ItemState::DiscardedNormal);
        assert_eq!(st(S1[4]), ItemState::Selected);
    }

    #[test]
    fn scenario_3_4_6() {
        let pref = vec![preset("Prefer high-resolution files")];
        let feed = run(
            &["[SubsPlease] Show A - 04 (720p)"],
            &{
                let mut f = default_filters();
                f.truncate(1);
                f.extend(pref);
                f
            },
            &ArchiveSet::default(),
            true,
        );
        assert_eq!(feed[0].state, ItemState::Selected);

        let mut archive = ArchiveSet::default();
        archive.titles.insert(S1[0].into());
        let feed = run(&S1, &default_filters(), &archive, true);
        assert_eq!(
            feed.iter().find(|i| i.item.title == S1[0]).unwrap().state,
            ItemState::DiscardedNormal
        );

        let feed = run(&S1, &default_filters(), &archive, false);
        assert!(feed.iter().all(|i| i.state != ItemState::Selected));
        assert_eq!(
            feed.iter().find(|i| i.item.title == S1[0]).unwrap().state,
            ItemState::DiscardedNormal
        );
    }

    #[test]
    fn scenario_5_7_8_9() {
        let disc = |opt| Filter {
            option: opt,
            conditions: vec![Condition::new(Element::MetaId, Operator::Equals, "3")],
            ..Filter::default()
        };
        let feed = run(
            &S1,
            &[disc(DiscardOption::Deactivate)],
            &ArchiveSet::default(),
            true,
        );
        assert_eq!(
            feed.iter().find(|i| i.item.title == S1[5]).unwrap().state,
            ItemState::DiscardedInactive
        );
        let feed = run(
            &S1,
            &[disc(DiscardOption::Hide)],
            &ArchiveSet::default(),
            true,
        );
        assert_eq!(feed.last().unwrap().state, ItemState::DiscardedHidden);

        let sel = Filter {
            action: FilterAction::Select,
            ..disc(DiscardOption::Default)
        };
        let d = disc(DiscardOption::Default);
        for fs in [vec![sel.clone(), d.clone()], vec![d, sel]] {
            let feed = run(&[S1[5]], &fs, &ArchiveSet::default(), true);
            assert_eq!(feed[0].state, ItemState::DiscardedNormal);
        }

        let scoped = Filter {
            action: FilterAction::Select,
            anime_ids: vec![MediaId(2)],
            match_mode: MatchMode::All,
            ..Filter::default()
        };
        let feed = run(&S1, &[scoped], &ArchiveSet::default(), true);
        let selected: Vec<_> = feed
            .iter()
            .filter(|i| i.state == ItemState::Selected)
            .map(|i| i.item.title.as_str())
            .collect();
        assert_eq!(selected, [S1[4]]);

        let pref = Filter {
            action: FilterAction::Prefer,
            match_mode: MatchMode::Any,
            conditions: vec![Condition::new(
                Element::EpisodeGroup,
                Operator::Equals,
                "SubsPlease",
            )],
            ..Filter::default()
        };
        let feed = run(&[S1[0], S1[1]], &[pref], &ArchiveSet::default(), true);
        assert_eq!(
            feed.iter().find(|i| i.item.title == S1[1]).unwrap().state,
            ItemState::DiscardedNormal
        );
    }

    #[test]
    fn scenario_10_idempotent_and_marks() {
        let a = run(&S1, &default_filters(), &ArchiveSet::default(), true);
        let b = run(&S1, &default_filters(), &ArchiveSet::default(), true);
        assert_eq!(states(&a), states(&b));
        let mut feed = a;
        let marks = HashMap::from([(S1[7].to_string(), true), (S1[0].to_string(), false)]);
        apply_marks(&mut feed, &marks);
        assert_eq!(
            feed.iter().find(|i| i.item.title == S1[7]).unwrap().state,
            ItemState::Selected
        );
        assert_eq!(
            feed.iter().find(|i| i.item.title == S1[0]).unwrap().state,
            ItemState::DiscardedNormal
        );
    }

    #[test]
    fn categories() {
        let c = |t: &str| categorize(&item(t), &ParsedRelease::parse(t));
        assert_eq!(
            c("[SubsPlease] Show A - 04 (1080p).mkv"),
            TorrentCategory::Anime
        );
        assert_eq!(
            c("[Judas] Show A (Season 1) [1080p] (Batch)"),
            TorrentCategory::Batch
        );
        assert_eq!(c("[Group] Show A - 01-12 [1080p]"), TorrentCategory::Batch);
        assert_eq!(c("[Group] Show A Vol.1 [BD 1080p]"), TorrentCategory::Batch);
        assert_eq!(
            c("[Group] Show A - NCOP1 (1080p).mkv"),
            TorrentCategory::Other
        );
        assert_eq!(c("[Group] Show A OST [FLAC].flac"), TorrentCategory::Other);
        assert_eq!(
            c("[Group] Show A [Complete] [1080p]"),
            TorrentCategory::Batch
        );
        let p = ParsedRelease::parse("[Group] Show A - 04v2 [720p]");
        assert_eq!(categorize(&item("x"), &p), TorrentCategory::Anime);
        assert_eq!(p.release_version, 2);
        let mut i = item("[SubsPlease] Show A - 04 (1080p).mkv");
        i.feed_category = "Anime - Batch".into();
        assert_eq!(
            categorize(&i, &ParsedRelease::parse(&i.title)),
            TorrentCategory::Batch
        );
        i.feed_category.clear();
        i.hint_category = Some(TorrentCategory::Batch);
        assert_eq!(
            categorize(&i, &ParsedRelease::parse(&i.title)),
            TorrentCategory::Batch
        );
    }

    #[test]
    fn column_texts() {
        let feed = run(
            &[
                "[Group] Show A - 04v2 [720p]",
                "[Group] Show A Vol.1-3 [BD 1080p]",
            ],
            &[],
            &ArchiveSet::default(),
            true,
        );
        let t: Vec<String> = feed.iter().map(episode_text).collect();
        assert_eq!(t[0], "4v2");
        assert!(t[1].starts_with("Vol. 1"));
    }

    #[test]
    fn matching_identifier() {
        use seiton_core::{AnimeId, MediaFormat, Titles};
        use seiton_matching::{EpisodeMapping, FirstEpisode, NoEpisodeData, TreeMedia};
        let anime = |id: u32, romaji: &str, eps: Option<u32>, start: FuzzyDate| Anime {
            id: AnimeId(id),
            titles: Titles {
                romaji: romaji.into(),
                ..Default::default()
            },
            episodes: eps,
            format: Some(MediaFormat::Tv),
            start_date: start,
            ..Default::default()
        };
        let today = FuzzyDate::new(2024, 6, 1);
        let mut s1 = anime(150672, "Oshi no Ko", Some(11), FuzzyDate::new(2023, 4, 12));
        let mut s2 = anime(
            166531,
            "Oshi no Ko 2nd Season",
            Some(13),
            FuzzyDate::new(2024, 7, 3),
        );
        s1.relations.push(seiton_core::Relation {
            relation_type: seiton_core::RelationType::Sequel,
            id: s2.id,
            format: Some(MediaFormat::Tv),
            status: Some(seiton_core::AiringStatus::Finished),
            title: String::new(),
        });
        s2.relations.push(seiton_core::Relation {
            relation_type: seiton_core::RelationType::Prequel,
            id: s1.id,
            format: Some(MediaFormat::Tv),
            status: Some(seiton_core::AiringStatus::Finished),
            title: String::new(),
        });
        let frieren = anime(
            154587,
            "Sousou no Frieren",
            Some(28),
            FuzzyDate::new(2023, 9, 29),
        );
        let future = anime(999, "Future Show", Some(12), FuzzyDate::new(2030, 1, 1));
        let pool: Vec<(Anime, Option<AnimeUserSettings>)> =
            [frieren.clone(), s1.clone(), future.clone()]
                .into_iter()
                .map(|a| (a, None))
                .collect();
        let id = MatchingIdentifier::new(&pool, Box::new(NoEpisodeData), today);
        let ident = |t: &str| id.identify(&ParsedRelease::parse(t), t);
        let r = ident("[SubsPlease] Sousou no Frieren - 12 (1080p) [ABCD1234].mkv").unwrap();
        assert_eq!((r.media_id, r.episode), (AnimeId(154587), Some((12, 12))));
        assert!(ident("[Group] Completely Different Thing - 01").is_none());
        assert!(ident("[Group] Future Show - 01 (1080p)").is_none());
        assert!(ident("[SubsPlease] Sousou no Frieren - 30 (1080p)").is_none());
        assert!(ident("[Group] Sousou no Frieren - NCOP1 (1080p).mkv").is_none());

        // Absolute redirect through the media tree: "Oshi no Ko - 16" -> S2 ep 5 (11 + 5).
        struct Data(Vec<Anime>);
        impl EpisodeData for Data {
            fn mapping(&self, id: AnimeId) -> Option<EpisodeMapping> {
                let (first, abs, count) = if id.0 == 150672 {
                    (1, 1, 11)
                } else {
                    (1, 12, 13)
                };
                Some(EpisodeMapping {
                    main_episode_count: count,
                    first_episode: Some(FirstEpisode {
                        episode_number: first,
                        absolute_episode_number: abs,
                        air_date: None,
                    }),
                    specials: vec![],
                })
            }
            fn media_tree(&self, id: AnimeId) -> Option<Vec<TreeMedia>> {
                let root = self.0.iter().find(|a| a.id == id)?;
                Some(
                    seiton_matching::walk_media_tree(root, |i| self.0.iter().find(|a| a.id == i))
                        .nodes,
                )
            }
        }
        let s2_aired = Anime {
            start_date: FuzzyDate::new(2024, 5, 1),
            ..s2.clone()
        };
        let pool: Vec<(Anime, Option<AnimeUserSettings>)> =
            vec![(s1.clone(), None), (s2_aired.clone(), None)];
        let id = MatchingIdentifier::new(&pool, Box::new(Data(vec![s1, s2_aired])), today);
        let t = "[SubsPlease] Oshi no Ko - 16 (1080p)";
        let r = id.identify(&ParsedRelease::parse(t), t).unwrap();
        assert_eq!(
            (r.media_id, r.episode, r.redirected),
            (AnimeId(166531), Some((5, 5)), true)
        );
    }
}
