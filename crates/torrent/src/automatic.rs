//! Automatic downloads (spec 8.11, #165), pure part: the filters decide what is wanted; this
//! decides which selected feed items to download now, which to hold for a better release, why
//! the rest stay, and which group searches widen the feed. The service fetches, persists the
//! waiting releases and enqueues the downloads.

use crate::examine::display_title;
use crate::filter::{
    Element, EvalCtx, Filter, FilterAction, MatchMode, Operator, RankOrder, condition_text,
    prefer_score, rank_values,
};
use crate::model::{AnimeLookup, Decision, ExaminedItem, ItemState, MediaId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// Most group searches per check (8.11.3), so a long filter list cannot flood a source.
pub const MAX_GROUP_SEARCHES: usize = 8;

/// Longest episode range checked against the library one episode at a time.
const MAX_RANGE_CHECK: u32 = 500;

/// Release order for one episode (7.7a): prefer filters matched, then the Rank filters in list
/// order (#194), then seeders (unknown lowest).
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Rank {
    pub prefer: u32,
    /// [`rank_values`]: not stored, recomputed from the current filters.
    #[serde(default)]
    pub values: Vec<Option<i64>>,
    pub seeders: Option<u32>,
}

impl Rank {
    pub fn of(filters: &[Filter], item: &ExaminedItem, ctx: &EvalCtx<'_>) -> Self {
        Rank {
            prefer: prefer_score(filters, item, ctx) as u32,
            values: rank_values(filters, item, ctx),
            seeders: item.item.seeders,
        }
    }

    /// Index of the Rank filter that puts `self` above `other`: the first value that differs,
    /// when the prefer counts tie. `None` when prefer filters or seeders decide.
    pub fn deciding_filter(&self, other: &Rank) -> Option<usize> {
        if self.prefer != other.prefer {
            return None;
        }
        self.values
            .iter()
            .zip(&other.values)
            .position(|(a, b)| a != b)
    }
}

/// A release held back while waiting for a better one (8.11.2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    /// Database id (0 = not stored yet).
    pub id: i64,
    pub media_id: MediaId,
    pub episode: (u32, u32),
    /// The best release found so far (trace cleared).
    pub item: ExaminedItem,
    pub rank: Rank,
    pub created_at: i64,
    /// When the best release so far is downloaded.
    pub due_at: i64,
}

/// Why a selected item is not downloaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Held {
    /// Every episode it covers is at or below the list progress.
    Watched,
    /// Every episode it covers is in the library.
    InLibrary,
    /// A queued or handed-off download already covers it.
    Downloading,
    /// The torrent client already has this torrent.
    InClient,
    /// Another selected release of the same episode was picked in this check.
    Duplicate,
}

impl Held {
    pub fn label(self) -> &'static str {
        match self {
            Held::Watched => "Already watched",
            Held::InLibrary => "Already in your library",
            Held::Downloading => "Already downloading",
            Held::InClient => "Already in your torrent client",
            Held::Duplicate => "Another release picked",
        }
    }
}

/// One thing the service should do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Download now.
    Download(ExaminedItem),
    /// First release of an episode: hold it until `due_at`.
    Wait(Waiting),
    /// A better release of a waiting episode: replace it, keeping the due time.
    Upgrade {
        id: i64,
        item: ExaminedItem,
        rank: Rank,
    },
}

/// Inputs of one check.
pub struct PlanInput<'a> {
    /// The examined feed with session marks applied: a checked item is a selected one.
    pub feed: &'a [ExaminedItem],
    pub lookup: &'a dyn AnimeLookup,
    pub rank: &'a dyn Fn(&ExaminedItem) -> Rank,
    /// Episode ranges `(media, first, last)` of active and handed-off downloads.
    pub downloading: &'a [(MediaId, u32, u32)],
    /// Lowercase info hashes the torrent client has.
    pub client_hashes: &'a HashSet<String>,
    pub waiting: &'a [Waiting],
    pub wait_minutes: u32,
    pub now: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub steps: Vec<Step>,
    /// Selected items that stay, by item key.
    pub held: Vec<(String, Held)>,
}

/// The `(media, episode range)` an item is tracked by, when both are known.
fn episode_key(it: &ExaminedItem) -> Option<(MediaId, (u32, u32))> {
    let m = it.media_id.filter(|m| m.0 > 0)?;
    let range = it.episode_range();
    (range.1 > 0).then_some((m, range))
}

/// Why `it` must not be downloaded, if anything. Unidentified items and items without an
/// episode number are only checked against the client.
pub fn held_reason(
    it: &ExaminedItem,
    lookup: &dyn AnimeLookup,
    downloading: &[(MediaId, u32, u32)],
    client_hashes: &HashSet<String>,
) -> Option<Held> {
    if it
        .item
        .info_hash
        .as_deref()
        .is_some_and(|h| client_hashes.contains(&h.to_ascii_lowercase()))
    {
        return Some(Held::InClient);
    }
    let (m, (lo, hi)) = episode_key(it)?;
    let lo = lo.max(1);
    if lookup.anime(m).is_some_and(|a| hi <= a.last_watched) {
        return Some(Held::Watched);
    }
    if hi - lo < MAX_RANGE_CHECK && (lo..=hi).all(|e| lookup.is_episode_available(m, e)) {
        return Some(Held::InLibrary);
    }
    if downloading
        .iter()
        .any(|&(dm, dlo, dhi)| dm == m && dlo.max(1) <= lo && hi <= dhi)
    {
        return Some(Held::Downloading);
    }
    None
}

/// Decide one check: every selected item is downloaded, held, or waits (8.11.1).
pub fn plan(input: &PlanInput<'_>) -> Plan {
    let mut out = Plan::default();
    let mut picked: HashSet<(MediaId, (u32, u32))> = HashSet::new();
    let mut hashes: HashSet<String> = HashSet::new();
    for it in input.feed.iter().filter(|i| i.state == ItemState::Selected) {
        if let Some(h) = held_reason(it, input.lookup, input.downloading, input.client_hashes) {
            out.held.push((it.item.key.clone(), h));
            continue;
        }
        let key = episode_key(it);
        let hash = it.item.info_hash.as_deref().map(str::to_ascii_lowercase);
        if key.is_some_and(|k| !picked.insert(k))
            || hash.as_ref().is_some_and(|h| !hashes.insert(h.clone()))
        {
            out.held.push((it.item.key.clone(), Held::Duplicate));
            continue;
        }
        let item = ExaminedItem {
            trace: Vec::new(),
            ..it.clone()
        };
        let Some((media_id, episode)) = key.filter(|_| input.wait_minutes > 0) else {
            out.steps.push(Step::Download(item));
            continue;
        };
        let rank = (input.rank)(it);
        match input
            .waiting
            .iter()
            .find(|w| w.media_id == media_id && w.episode == episode)
        {
            Some(w) if rank > w.rank && w.item.item.key != it.item.key => {
                out.steps.push(Step::Upgrade {
                    id: w.id,
                    item,
                    rank,
                });
            }
            Some(_) => {}
            None => out.steps.push(Step::Wait(Waiting {
                id: 0,
                media_id,
                episode,
                item,
                rank,
                created_at: input.now,
                due_at: input.now + i64::from(input.wait_minutes) * 60,
            })),
        }
    }
    out
}

/// What to do with a waiting release whose time is up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DueStep {
    Download {
        id: i64,
        item: Box<ExaminedItem>,
    },
    /// Not needed any more (watched, in the library, downloading meanwhile).
    Drop {
        id: i64,
        reason: Held,
    },
}

/// Waiting releases that are due now: their time is up, or waiting was turned off (0).
pub fn due(
    waiting: &[Waiting],
    lookup: &dyn AnimeLookup,
    downloading: &[(MediaId, u32, u32)],
    client_hashes: &HashSet<String>,
    wait_minutes: u32,
    now: i64,
) -> Vec<DueStep> {
    waiting
        .iter()
        .filter(|w| wait_minutes == 0 || w.due_at <= now)
        .map(
            |w| match held_reason(&w.item, lookup, downloading, client_hashes) {
                Some(reason) => DueStep::Drop { id: w.id, reason },
                None => DueStep::Download {
                    id: w.id,
                    item: Box::new(w.item.clone()),
                },
            },
        )
        .collect()
}

/// When the service should wake for the next waiting release.
pub fn next_due(waiting: &[Waiting]) -> Option<i64> {
    waiting.iter().map(|w| w.due_at).min()
}

// ---- Feed verdicts (8.11.4) -------------------------------------------------------------------

/// What happens to one feed item, in the words of the Feed's verdict column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Automatic downloads are on and the next check downloads it (or holds it to wait).
    WillDownload,
    /// A filter selected it; automatic downloads are off, so it is yours to download.
    Selected,
    /// The best release so far of its episode; downloads at this time.
    Waiting(i64),
    /// Selected, but not downloaded.
    Held(Held),
    /// Not selected, with the reason ([`reason_label`]).
    Skipped(String),
    /// Another selected release of the same episode ranks higher (7.7a, #194), with the reason
    /// ([`reason_label`]).
    Outranked(String),
}

impl Verdict {
    /// A selected item that is not held back.
    pub fn is_download(&self) -> bool {
        matches!(
            self,
            Verdict::WillDownload | Verdict::Selected | Verdict::Waiting(_)
        )
    }
}

/// The verdict of every feed item, in feed order. Follows [`plan`] without the client's
/// hashes (the UI does not ask the client), so "Already in your torrent client" only shows in
/// the check summary. Selected releases of an episode that is already waiting read as
/// "Another release picked".
pub fn verdicts(
    feed: &[ExaminedItem],
    lookup: &dyn AnimeLookup,
    downloading: &[(MediaId, u32, u32)],
    waiting: &[Waiting],
    filters: &[Filter],
    automatic: bool,
) -> Vec<Verdict> {
    let none = HashSet::new();
    let mut picked: HashSet<(MediaId, (u32, u32))> =
        waiting.iter().map(|w| (w.media_id, w.episode)).collect();
    let mut hashes: HashSet<String> = HashSet::new();
    feed.iter()
        .map(|it| {
            if it.state != ItemState::Selected {
                let reason = reason_label(it.decision.as_ref(), filters);
                return match it.decision {
                    Some(Decision::OtherRelease | Decision::RankedLower { .. }) => {
                        Verdict::Outranked(reason)
                    }
                    _ => Verdict::Skipped(reason),
                };
            }
            if !automatic {
                return Verdict::Selected;
            }
            if let Some(w) = waiting.iter().find(|w| w.item.item.key == it.item.key) {
                return Verdict::Waiting(w.due_at);
            }
            if let Some(h) = held_reason(it, lookup, downloading, &none) {
                return Verdict::Held(h);
            }
            let hash = it.item.info_hash.as_deref().map(str::to_ascii_lowercase);
            if episode_key(it).is_some_and(|k| !picked.insert(k))
                || hash.is_some_and(|h| !hashes.insert(h))
            {
                return Verdict::Held(Held::Duplicate);
            }
            Verdict::WillDownload
        })
        .collect()
}

// ---- group searches (8.11.3) ------------------------------------------------------------------

/// Search queries for the release groups named in enabled select and prefer filters:
/// `"{group} {resolution}"` when the same filter also names a resolution, else `"{group}"`.
/// Placeholders (`%var%`, the "[Fansub]" preset's "(change this)") are left out.
pub fn group_queries(filters: &[Filter]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for f in filters.iter().filter(|f| f.enabled) {
        // Torrent preferences (8.12) name their group in a Skip filter too.
        if let Some(p) = f
            .anime_ids
            .first()
            .and_then(|id| crate::prefs::TorrentPrefs::from_filter(f, *id))
        {
            if !p.group.is_empty() {
                let q = match p.resolution.as_str() {
                    "" => p.group.clone(),
                    r => format!("{} {r}", p.group),
                };
                if seen.insert(q.to_lowercase()) {
                    out.push(q);
                }
            }
            continue;
        }
        if matches!(f.action, FilterAction::Discard | FilterAction::Rank) {
            continue;
        }
        let equals = |e: Element| {
            f.conditions
                .iter()
                .filter(move |c| c.element == e && c.op == Operator::Equals)
                .map(|c| c.value.trim())
                .filter(|v| !v.is_empty() && !v.contains('%') && !v.contains("(change this)"))
        };
        let resolution = equals(Element::EpisodeVideoResolution).next();
        for group in equals(Element::EpisodeGroup) {
            let q = match resolution {
                Some(r) => format!("{group} {r}"),
                None => group.to_string(),
            };
            if seen.insert(q.to_lowercase()) {
                out.push(q);
            }
        }
    }
    out.truncate(MAX_GROUP_SEARCHES);
    out
}

/// Item `extra` key marking an item found by a group search; the value is the query.
pub const VIA_SEARCH: &str = "seiton:via_search";

// ---- reasons and the check summary --------------------------------------------------------

/// Short words for what left an item unselected (Feed verdicts, the check summary). Default
/// filters get plain words; other filters show their name.
pub fn reason_label(decision: Option<&Decision>, filters: &[Filter]) -> String {
    let Some(d) = decision else {
        return "No filter selected it".into();
    };
    match d {
        Decision::Archived => "Already downloaded or skipped".into(),
        Decision::OtherRelease => "Another release picked".into(),
        Decision::RankedLower { name, .. } => format!("Ranked lower: {name}"),
        Decision::Marked => "Unchecked by hand".into(),
        Decision::Filter { id, name } => {
            let f = filters
                .iter()
                .find(|f| *id != 0 && f.id == *id)
                .or_else(|| filters.iter().find(|f| f.name == *name));
            f.and_then(filter_words).unwrap_or_else(|| name.clone())
        }
    }
}

/// Plain words for the default discard filters, recognised by their conditions so a renamed
/// copy still reads well.
fn filter_words(f: &Filter) -> Option<String> {
    if let Some(w) = crate::prefs::skip_words(f) {
        return Some(w.into());
    }
    if f.action != FilterAction::Discard {
        return None;
    }
    let has = |e: Element, op: Operator, v: &str| {
        f.conditions
            .iter()
            .any(|c| c.element == e && c.op == op && c.value.eq_ignore_ascii_case(v))
    };
    if has(
        Element::EpisodeNumber,
        Operator::IsLessThanOrEqualTo,
        "%watched%",
    ) {
        return Some("Already watched or have".into());
    }
    if f.conditions.len() == 1 && f.anime_ids.is_empty() {
        let words = [
            ("0", "Not in your list"),
            ("2", "Completed"),
            ("3", "On hold"),
            ("4", "Dropped"),
        ];
        for (v, w) in words {
            if has(Element::UserStatus, Operator::Equals, v) {
                return Some(w.into());
            }
        }
    }
    if f.conditions.len() > 1
        && f.conditions
            .iter()
            .all(|c| c.element == Element::EpisodeVideoType && c.op == Operator::Contains)
    {
        return Some("Bad video keywords".into());
    }
    None
}

/// The action word the UI shows for a filter: "Skip" (stored as discard, #165), "Select",
/// "Prefer" or "Rank" (#194).
pub fn action_word(a: FilterAction) -> &'static str {
    match a {
        FilterAction::Discard => "Skip",
        FilterAction::Select => "Select",
        FilterAction::Prefer => "Prefer",
        FilterAction::Rank => "Rank",
    }
}

/// The filter in one plain sentence (Settings > Torrents > Filters and the editor preview):
/// `Skip torrents when episode number is less than or equal to your progress`.
pub fn filter_sentence(f: &Filter, lookup: &dyn AnimeLookup) -> String {
    let what = match f.anime_ids.as_slice() {
        [] => "torrents".to_string(),
        [id] => match lookup.anime(*id) {
            Some(a) => format!("torrents of {}", a.preferred_title),
            None => "torrents of 1 anime".to_string(),
        },
        ids => format!("torrents of {} anime", ids.len()),
    };
    let verb = action_word(f.action);
    // "Rank torrents by seeders, highest first" (#194).
    let verb_what = if f.action == FilterAction::Rank {
        let order = match f.rank.order {
            RankOrder::Higher => "highest",
            RankOrder::Lower => "lowest",
        };
        format!(
            "{verb} {what} by {}, {order} first",
            f.rank.element.label().to_lowercase()
        )
    } else {
        format!("{verb} {what}")
    };
    if f.conditions.is_empty() {
        return match f.action {
            FilterAction::Rank => verb_what,
            _ => format!("{verb} all {what}"),
        };
    }
    let join = match f.match_mode {
        MatchMode::All => " and ",
        MatchMode::Any => " or ",
    };
    let conditions: Vec<String> = f
        .conditions
        .iter()
        .map(|c| {
            let text = condition_text(c, lookup)
                .replace("\"%watched%\"", "your progress")
                .replace("\"%total%\"", "the episode count");
            let mut chars = text.chars();
            match chars.next() {
                Some(first) => first.to_lowercase().chain(chars).collect(),
                None => text,
            }
        })
        .collect();
    format!("{verb_what} when {}", conditions.join(join))
}

/// Outcome of one check, for the Torrents status card (8.11.4).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckSummary {
    pub at: i64,
    /// Automatic downloads were on for this check.
    pub automatic: bool,
    pub looked_at: usize,
    pub searches: usize,
    /// "Title · 19", in feed order.
    pub downloaded: Vec<String>,
    /// The queue starts on a button (#285): `downloaded` went to the queue on hold.
    #[serde(default)]
    pub held: bool,
    /// "Title · 19" and when it downloads.
    pub waiting: Vec<(String, i64)>,
    /// Reason label and count, most first.
    pub skipped: Vec<(String, usize)>,
}

impl CheckSummary {
    pub fn skipped_total(&self) -> usize {
        self.skipped.iter().map(|(_, n)| n).sum()
    }
}

/// "Title · 19" for summaries and notifications.
pub fn episode_title(it: &ExaminedItem, lookup: &dyn AnimeLookup) -> String {
    // The range only: a version suffix ("19v2") is noise in a summary.
    let ep = match it.episode_range() {
        (_, 0) => String::new(),
        (a, b) if b > a => format!("{a}-{b}"),
        (_, b) => b.to_string(),
    };
    let title = display_title(it, lookup);
    if ep.is_empty() {
        title
    } else {
        format!("{title} · {ep}")
    }
}

/// Summarize a check. `plan` is `None` when automatic downloads are off: then selected items
/// are neither downloaded nor counted as skipped.
pub fn summarize(
    feed: &[ExaminedItem],
    plan: Option<&Plan>,
    waiting: &[Waiting],
    filters: &[Filter],
    lookup: &dyn AnimeLookup,
    searches: usize,
    now: i64,
) -> CheckSummary {
    let mut skipped: BTreeMap<String, usize> = BTreeMap::new();
    for it in feed.iter().filter(|i| i.state != ItemState::Selected) {
        *skipped
            .entry(reason_label(it.decision.as_ref(), filters))
            .or_default() += 1;
    }
    let mut s = CheckSummary {
        at: now,
        automatic: plan.is_some(),
        looked_at: feed.len(),
        searches,
        ..Default::default()
    };
    if let Some(plan) = plan {
        for (_, h) in &plan.held {
            *skipped.entry(h.label().to_string()).or_default() += 1;
        }
        for step in &plan.steps {
            match step {
                Step::Download(it) => s.downloaded.push(episode_title(it, lookup)),
                Step::Wait(w) => s.waiting.push((episode_title(&w.item, lookup), w.due_at)),
                Step::Upgrade { .. } => {}
            }
        }
        // Episodes still waiting from earlier checks.
        for w in waiting {
            let t = episode_title(&w.item, lookup);
            if !s.waiting.iter().any(|(x, _)| *x == t) {
                s.waiting.push((t, w.due_at));
            }
        }
    }
    let mut skipped: Vec<(String, usize)> = skipped.into_iter().collect();
    skipped.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    s.skipped = skipped;
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::{Condition, default_filters, presets};
    use crate::model::{
        AnimeView, MyStatus, ParsedRelease, SeriesStatus, SnapshotLookup, TorrentItem,
    };

    fn lookup() -> SnapshotLookup {
        let mut l = SnapshotLookup::default();
        for (id, title, watched) in [(1, "Dandadan", 18), (2, "Frieren", 11)] {
            l.insert(AnimeView {
                id: MediaId(id),
                preferred_title: title.into(),
                my_status: MyStatus::Watching,
                airing_status: SeriesStatus::Airing,
                last_watched: watched,
                ..Default::default()
            });
        }
        l.available.insert(MediaId(2), HashSet::from([12]));
        l
    }

    fn item(key: &str, media: u32, ep: u32, seeders: Option<u32>) -> ExaminedItem {
        ExaminedItem {
            item: TorrentItem {
                key: key.into(),
                title: key.into(),
                info_hash: Some(format!("HASH{key}")),
                seeders,
                ..Default::default()
            },
            parsed: ParsedRelease {
                episode_numbers: vec![ep],
                ..Default::default()
            },
            media_id: (media > 0).then_some(MediaId(media)),
            episode: (media > 0).then_some((ep, ep)),
            category: crate::model::TorrentCategory::Anime,
            new_episode: true,
            state: ItemState::Selected,
            trace: Vec::new(),
            decision: None,
        }
    }

    fn by_seeders(it: &ExaminedItem) -> Rank {
        Rank {
            seeders: it.item.seeders,
            ..Rank::default()
        }
    }

    fn run(feed: &[ExaminedItem], waiting: &[Waiting], wait: u32) -> Plan {
        let l = lookup();
        plan(&PlanInput {
            feed,
            lookup: &l,
            rank: &by_seeders,
            downloading: &[(MediaId(1), 20, 20)],
            client_hashes: &HashSet::from(["hashinclient".to_string()]),
            waiting,
            wait_minutes: wait,
            now: 1000,
        })
    }

    #[test]
    fn downloads_new_selected_episodes_and_holds_the_rest() {
        let mut blank = item("blank", 1, 22, None);
        blank.state = ItemState::Blank;
        let feed = vec![
            item("new", 1, 19, None),
            item("watched", 1, 18, None),
            item("library", 2, 12, None),
            item("queued", 1, 20, None),
            item("inclient", 1, 21, None),
            item("dup", 1, 19, None),
            item("unidentified", 0, 3, None),
            blank,
        ];
        let p = run(&feed, &[], 0);
        let downloaded: Vec<&str> = p
            .steps
            .iter()
            .map(|s| match s {
                Step::Download(it) => it.item.key.as_str(),
                _ => panic!("no waiting without wait minutes"),
            })
            .collect();
        assert_eq!(downloaded, ["new", "unidentified"]);
        let held: Vec<(&str, Held)> = p.held.iter().map(|(k, h)| (k.as_str(), *h)).collect();
        assert_eq!(
            held,
            [
                ("watched", Held::Watched),
                ("library", Held::InLibrary),
                ("queued", Held::Downloading),
                ("inclient", Held::InClient),
                ("dup", Held::Duplicate),
            ]
        );
    }

    #[test]
    fn a_batch_counts_as_watched_or_owned_only_when_all_of_it_is() {
        let l = lookup();
        let mut batch = item("batch", 1, 1, None);
        batch.episode = Some((17, 19));
        assert_eq!(held_reason(&batch, &l, &[], &HashSet::new()), None);
        batch.episode = Some((1, 18));
        assert_eq!(
            held_reason(&batch, &l, &[], &HashSet::new()),
            Some(Held::Watched)
        );
        // A queued single episode does not cover a batch around it.
        batch.episode = Some((19, 21));
        assert_eq!(
            held_reason(&batch, &l, &[(MediaId(1), 20, 20)], &HashSet::new()),
            None
        );
        assert_eq!(
            held_reason(&batch, &l, &[(MediaId(1), 1, 24)], &HashSet::new()),
            Some(Held::Downloading)
        );
    }

    #[test]
    fn waiting_holds_the_first_release_and_upgrades_to_a_better_one() {
        let first = run(&[item("a", 1, 19, Some(5))], &[], 30);
        let Step::Wait(w) = &first.steps[0] else {
            panic!("expected a wait: {first:?}")
        };
        assert_eq!(
            (w.media_id, w.episode, w.due_at),
            (MediaId(1), (19, 19), 2800)
        );
        let stored = Waiting { id: 7, ..w.clone() };

        // The same release again, or a worse one: keep waiting, nothing to do.
        let same = run(
            &[item("a", 1, 19, Some(5)), item("b", 1, 19, Some(2))],
            std::slice::from_ref(&stored),
            30,
        );
        assert!(same.steps.is_empty(), "{same:?}");

        // A better one replaces it.
        let better = run(
            &[item("c", 1, 19, Some(50))],
            std::slice::from_ref(&stored),
            30,
        );
        assert!(
            matches!(&better.steps[..], [Step::Upgrade { id: 7, item, .. }] if item.item.key == "c")
        );

        // Unidentified items cannot wait: they download at once.
        let unknown = run(&[item("u", 0, 1, None)], &[], 30);
        assert!(matches!(&unknown.steps[..], [Step::Download(_)]));
    }

    #[test]
    fn due_downloads_or_drops_waiting_releases() {
        let l = lookup();
        let w = |id, media, ep, due_at| Waiting {
            id,
            media_id: MediaId(media),
            episode: (ep, ep),
            item: item(&format!("w{id}"), media, ep, None),
            rank: Rank::default(),
            created_at: 0,
            due_at,
        };
        let waiting = vec![w(1, 1, 19, 500), w(2, 1, 18, 500), w(3, 1, 22, 5000)];
        let steps = due(&waiting, &l, &[], &HashSet::new(), 30, 1000);
        assert_eq!(steps.len(), 2);
        assert!(matches!(&steps[0], DueStep::Download { id: 1, .. }));
        assert_eq!(
            steps[1],
            DueStep::Drop {
                id: 2,
                reason: Held::Watched
            }
        );
        // Waiting turned off: everything is due.
        assert_eq!(due(&waiting, &l, &[], &HashSet::new(), 0, 1000).len(), 3);
        assert_eq!(next_due(&waiting), Some(500));
    }

    #[test]
    fn group_queries_come_from_select_and_prefer_filters() {
        let fansub = |group: &str, res: Option<&str>, action| Filter {
            action,
            conditions: std::iter::once(Condition::new(
                Element::EpisodeGroup,
                Operator::Equals,
                group,
            ))
            .chain(
                res.map(|r| Condition::new(Element::EpisodeVideoResolution, Operator::Equals, r)),
            )
            .collect(),
            ..Filter::default()
        };
        let mut off = fansub("Off", None, FilterAction::Prefer);
        off.enabled = false;
        let filters = vec![
            fansub("SubsPlease", Some("1080p"), FilterAction::Prefer),
            fansub("subsplease", Some("1080P"), FilterAction::Select),
            fansub("Erai-raws", None, FilterAction::Select),
            fansub("Skipped", None, FilterAction::Discard),
            fansub("%group%", None, FilterAction::Prefer),
            off,
            presets()
                .into_iter()
                .find(|p| p.filter.name == "[Show] Anime")
                .unwrap()
                .filter, // "[Show] Anime" placeholder
        ];
        assert_eq!(group_queries(&filters), ["SubsPlease 1080p", "Erai-raws"]);
        assert!(group_queries(&default_filters()).is_empty());

        // Torrent preferences name their group in a Skip filter ("Like my other anime", 8.12).
        let prefs = crate::prefs::TorrentPrefs {
            group: "Judas".into(),
            resolution: "720p".into(),
            ..Default::default()
        };
        let f = prefs.to_filter(MediaId(1), "Show").unwrap();
        assert_eq!(f.action, FilterAction::Discard);
        assert_eq!(group_queries(std::slice::from_ref(&f)), ["Judas 720p"]);
        // ... and in reasons it reads as plain words.
        let reason = reason_label(
            Some(&Decision::Filter {
                id: 0,
                name: f.name.clone(),
            }),
            &[f],
        );
        assert_eq!(reason, "Not your preferred release");
    }

    #[test]
    fn default_filters_get_plain_reasons() {
        let mut filters = default_filters();
        for (i, f) in filters.iter_mut().enumerate() {
            f.id = i as i64 + 1;
        }
        let by_name = |name: &str| {
            let f = filters.iter().find(|f| f.name == name).unwrap();
            reason_label(
                Some(&Decision::Filter {
                    id: f.id,
                    name: f.name.clone(),
                }),
                &filters,
            )
        };
        assert_eq!(by_name("Discard dropped"), "Dropped");
        assert_eq!(
            by_name("Discard and deactivate not-in-list anime"),
            "Not in your list"
        );
        assert_eq!(
            by_name("Discard watched and available episodes"),
            "Already watched or have"
        );
        assert_eq!(
            by_name("Select currently watching"),
            "Select currently watching"
        );
        assert_eq!(reason_label(None, &filters), "No filter selected it");
        assert_eq!(
            reason_label(Some(&Decision::OtherRelease), &filters),
            "Another release picked"
        );
        let bad = presets()
            .into_iter()
            .find(|p| p.filter.name == "Discard bad video keywords")
            .unwrap()
            .filter;
        assert_eq!(
            reason_label(
                Some(&Decision::Filter {
                    id: 0,
                    name: bad.name.clone()
                }),
                &[bad]
            ),
            "Bad video keywords"
        );
    }

    #[test]
    fn summary_counts_outcomes() {
        let l = lookup();
        let mut dropped = item("dropped", 1, 30, None);
        dropped.state = ItemState::DiscardedNormal;
        dropped.decision = Some(Decision::Filter {
            id: 0,
            name: "Something custom".into(),
        });
        let feed = vec![
            item("new", 1, 19, None),
            item("watched", 1, 18, None),
            dropped,
        ];
        let p = run(&feed, &[], 0);
        let s = summarize(&feed, Some(&p), &[], &[], &l, 2, 1000);
        assert!(s.automatic);
        assert_eq!((s.looked_at, s.searches), (3, 2));
        assert_eq!(s.downloaded, ["Dandadan · 19"]);
        assert_eq!(
            s.skipped,
            [
                ("Already watched".to_string(), 1),
                ("Something custom".to_string(), 1)
            ]
        );
        assert_eq!(s.skipped_total(), 2);

        // Off: selected items are not counted as skipped or downloaded.
        let off = summarize(&feed, None, &[], &[], &l, 0, 1000);
        assert!(!off.automatic && off.downloaded.is_empty());
        assert_eq!(off.skipped_total(), 1);
    }

    #[test]
    fn verdicts_follow_the_plan() {
        let l = lookup();
        let mut skipped = item("skipped", 1, 30, None);
        skipped.state = ItemState::DiscardedNormal;
        skipped.decision = Some(Decision::Archived);
        let waiting = Waiting {
            id: 7,
            media_id: MediaId(1),
            episode: (21, 21),
            item: item("waiting", 1, 21, Some(3)),
            rank: Rank::default(),
            created_at: 0,
            due_at: 5000,
        };
        let feed = vec![
            item("new", 1, 19, None),
            item("copy", 1, 19, None),
            item("watched", 1, 18, None),
            item("downloading", 1, 20, None),
            item("waiting", 1, 21, Some(3)),
            item("other", 1, 21, Some(9)),
            skipped,
        ];
        let downloading = [(MediaId(1), 20, 20)];
        let v = verdicts(
            &feed,
            &l,
            &downloading,
            std::slice::from_ref(&waiting),
            &[],
            true,
        );
        assert_eq!(
            v,
            [
                Verdict::WillDownload,
                Verdict::Held(Held::Duplicate),
                Verdict::Held(Held::Watched),
                Verdict::Held(Held::Downloading),
                Verdict::Waiting(5000),
                Verdict::Held(Held::Duplicate),
                Verdict::Skipped("Already downloaded or skipped".into()),
            ]
        );
        assert!(v[0].is_download() && v[4].is_download() && !v[1].is_download());

        // Off: selected items are the user's to download.
        let off = verdicts(&feed, &l, &downloading, &[waiting], &[], false);
        assert_eq!(off[0], Verdict::Selected);
        assert_eq!(off[2], Verdict::Selected);
        assert!(matches!(off[6], Verdict::Skipped(_)));
    }

    #[test]
    fn filters_read_as_sentences() {
        let l = lookup();
        let watched = default_filters()
            .into_iter()
            .find(|f| filter_words(f).as_deref() == Some("Already watched or have"))
            .unwrap();
        let s = filter_sentence(&watched, &l);
        assert!(s.starts_with("Skip torrents when "), "{s}");
        assert!(s.contains("your progress"), "{s}");

        let mut f = Filter {
            action: FilterAction::Prefer,
            match_mode: MatchMode::Any,
            anime_ids: vec![MediaId(2)],
            conditions: vec![
                Condition::new(Element::EpisodeGroup, Operator::Equals, "SubsPlease"),
                Condition::new(Element::EpisodeVideoResolution, Operator::Equals, "1080p"),
            ],
            ..Default::default()
        };
        assert_eq!(
            filter_sentence(&f, &l),
            "Prefer torrents of Frieren when episode fansub group is \"SubsPlease\" or \
             episode video resolution is \"1080p\""
        );
        f.conditions.clear();
        f.anime_ids.push(MediaId(1));
        assert_eq!(filter_sentence(&f, &l), "Prefer all torrents of 2 anime");

        // Rank filters (#194) say what they order by; conditions are optional.
        let mut rank = default_filters()
            .into_iter()
            .find(|f| f.action == FilterAction::Rank)
            .unwrap();
        assert_eq!(
            filter_sentence(&rank, &l),
            "Rank torrents by episode video resolution, highest first"
        );
        rank.rank.order = RankOrder::Lower;
        rank.conditions = vec![Condition::new(
            Element::EpisodeGroup,
            Operator::Equals,
            "Gecko",
        )];
        assert_eq!(
            filter_sentence(&rank, &l),
            "Rank torrents by episode video resolution, lowest first when episode fansub group \
             is \"Gecko\""
        );
    }

    #[test]
    fn outranked_releases_are_not_skipped() {
        let l = lookup();
        let mut ranked = item("a", 1, 5, Some(3));
        ranked.state = ItemState::Blank;
        ranked.decision = Some(Decision::RankedLower {
            id: 4,
            name: "Prefer high-resolution files".into(),
        });
        let mut other = ranked.clone();
        other.decision = Some(Decision::OtherRelease);
        let v = verdicts(&[ranked, other], &l, &[], &[], &[], true);
        assert_eq!(
            v,
            [
                Verdict::Outranked("Ranked lower: Prefer high-resolution files".into()),
                Verdict::Outranked("Another release picked".into()),
            ]
        );
    }
}
