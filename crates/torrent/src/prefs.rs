//! Torrent preferences for one anime (8.12, #165): the release group, resolution, words to leave
//! out and words that must appear, and whether new episodes download. They are stored as one
//! filter scoped to the anime, "[Show] Title", so the filter list stays the only place that
//! says what is wanted. Also converts the old auto-downloader's rules and profiles into
//! preferences (13).

use crate::filter::{Condition, DiscardOption, Element, Filter, FilterAction, MatchMode, Operator};
use crate::model::{AnimeLookup, MediaId};
use serde::{Deserialize, Serialize};

/// Name prefix of the preferences filter.
pub const PREFIX: &str = "[Show] ";
/// Taiga's per-anime group filter (8.10), read as preferences too.
const FANSUB_PREFIX: &str = "[Fansub] ";

/// "Download new episodes" in the Torrent preferences dialog.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewEpisodes {
    /// Your other filters decide; the preferences only pick the release.
    #[default]
    LikeOthers,
    /// Releases that match the preferences are selected even when no Select filter picks
    /// the anime (on hold, completed...). Skip filters still win.
    Always,
    /// Every release of the anime is skipped.
    Never,
}

impl NewEpisodes {
    pub const ALL: [NewEpisodes; 3] = [
        NewEpisodes::LikeOthers,
        NewEpisodes::Always,
        NewEpisodes::Never,
    ];

    pub fn label(self) -> &'static str {
        match self {
            NewEpisodes::LikeOthers => "Like my other anime",
            NewEpisodes::Always => "Always",
            NewEpisodes::Never => "Never",
        }
    }
}

/// One anime's torrent preferences. Empty fields mean "any".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TorrentPrefs {
    /// Release group ("SubsPlease"), compared case-insensitively.
    pub group: String,
    /// Video resolution ("1080p"), compared by height.
    pub resolution: String,
    /// Words the torrent name must not contain.
    pub exclude: Vec<String>,
    /// Words the torrent name must contain.
    pub require: Vec<String>,
    pub new_episodes: NewEpisodes,
}

impl TorrentPrefs {
    /// Nothing set: no filter is needed.
    pub fn is_empty(&self) -> bool {
        self.new_episodes == NewEpisodes::LikeOthers && !self.picks_release()
    }

    /// Any of group, resolution or words is set.
    pub fn picks_release(&self) -> bool {
        !self.group.trim().is_empty()
            || !self.resolution.trim().is_empty()
            || !self.exclude.is_empty()
            || !self.require.is_empty()
    }

    /// Trim the fields and drop empty and repeated words.
    pub fn normalized(mut self) -> Self {
        fn words(v: Vec<String>) -> Vec<String> {
            let mut out: Vec<String> = Vec::new();
            for w in v.into_iter().map(|w| w.trim().to_string()) {
                if !w.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(&w)) {
                    out.push(w);
                }
            }
            out
        }
        self.group = self.group.trim().to_string();
        self.resolution = self.resolution.trim().to_string();
        self.exclude = words(self.exclude);
        self.require = words(self.require);
        if self.new_episodes == NewEpisodes::Never {
            // Nothing downloads, so there is no release to pick.
            self.group.clear();
            self.resolution.clear();
            self.exclude.clear();
            self.require.clear();
        }
        self
    }

    /// The filter that stores these preferences (`None` when empty).
    ///
    /// * Like my other anime: a scoped **Skip** filter matching *any* release that is not the
    ///   preferred one (another group, another resolution, an excluded word, a missing word).
    ///   It selects nothing, so the other filters still decide whether the anime downloads.
    /// * Always: a scoped **Prefer** filter matching *all* of the preferences. Taiga's strong
    ///   preference (8.6 point 4) selects what matches and skips the rest, like "[Fansub]".
    /// * Never: a scoped Skip filter without conditions, which matches every release.
    pub fn to_filter(&self, id: MediaId, title: &str) -> Option<Filter> {
        let p = self.clone().normalized();
        if p.is_empty() {
            return None;
        }
        let always = p.new_episodes == NewEpisodes::Always;
        let is = if always {
            Operator::Equals
        } else {
            Operator::NotEquals
        };
        let (has, lacks) = if always {
            (Operator::Contains, Operator::NotContains)
        } else {
            (Operator::NotContains, Operator::Contains)
        };
        let mut conditions = Vec::new();
        if !p.group.is_empty() {
            conditions.push(Condition::new(Element::EpisodeGroup, is, &p.group));
        }
        if !p.resolution.is_empty() {
            conditions.push(Condition::new(
                Element::EpisodeVideoResolution,
                is,
                &p.resolution,
            ));
        }
        for w in &p.require {
            conditions.push(Condition::new(Element::FileTitle, has, w));
        }
        for w in &p.exclude {
            conditions.push(Condition::new(Element::FileTitle, lacks, w));
        }
        let (action, match_mode) = match p.new_episodes {
            NewEpisodes::Always => (FilterAction::Prefer, MatchMode::All),
            NewEpisodes::LikeOthers => (FilterAction::Discard, MatchMode::Any),
            NewEpisodes::Never => {
                conditions.clear();
                (FilterAction::Discard, MatchMode::All)
            }
        };
        Some(Filter {
            name: format!("{PREFIX}{title}"),
            action,
            match_mode,
            option: DiscardOption::Default,
            anime_ids: vec![id],
            conditions,
            ..Filter::default()
        })
    }

    /// Read preferences back from a filter written by [`Self::to_filter`], or from a Taiga
    /// "[Fansub]" filter. `None` for any other filter, including a "[Show]" filter edited
    /// into something the dialog cannot show.
    pub fn from_filter(f: &Filter, id: MediaId) -> Option<TorrentPrefs> {
        if f.anime_ids != [id] {
            return None;
        }
        let show = f.name.starts_with(PREFIX);
        if !show && !f.name.starts_with(FANSUB_PREFIX) {
            return None;
        }
        let mut p = TorrentPrefs::default();
        let (is, has, lacks) = match (f.action, f.match_mode) {
            (FilterAction::Prefer, MatchMode::All) => {
                p.new_episodes = NewEpisodes::Always;
                (Operator::Equals, Operator::Contains, Operator::NotContains)
            }
            (FilterAction::Discard, MatchMode::All) if show && f.conditions.is_empty() => {
                p.new_episodes = NewEpisodes::Never;
                return Some(p);
            }
            (FilterAction::Discard, MatchMode::Any) if show && !f.conditions.is_empty() => (
                Operator::NotEquals,
                Operator::NotContains,
                Operator::Contains,
            ),
            _ => return None,
        };
        for c in &f.conditions {
            let v = c.value.clone();
            match c.element {
                Element::EpisodeGroup if c.op == is && p.group.is_empty() => p.group = v,
                Element::EpisodeVideoResolution if c.op == is && p.resolution.is_empty() => {
                    p.resolution = v
                }
                Element::FileTitle if c.op == has => p.require.push(v),
                Element::FileTitle if c.op == lacks => p.exclude.push(v),
                _ => return None,
            }
        }
        Some(p)
    }
}

/// What the filter list says about one anime's preferences.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrefsInFilters {
    pub prefs: TorrentPrefs,
    /// Index of the filter holding them.
    pub index: Option<usize>,
    /// Other enabled filters that name this anime (scoped to it, among others, or naming its
    /// id), which also decide its releases. The dialog lists them.
    pub others: Vec<String>,
}

/// Find an anime's preferences in the filter list (the first matching filter).
pub fn find(filters: &[Filter], id: MediaId) -> PrefsInFilters {
    let mut out = PrefsInFilters::default();
    for (i, f) in filters.iter().enumerate() {
        if out.index.is_none()
            && let Some(p) = TorrentPrefs::from_filter(f, id)
        {
            out.prefs = p;
            out.index = Some(i);
            continue;
        }
        let names_it = f.anime_ids.contains(&id)
            || f.conditions.iter().any(|c| {
                c.element == Element::MetaId
                    && c.op == Operator::Equals
                    && c.value.trim() == id.0.to_string()
            });
        if f.enabled && names_it {
            out.others.push(f.name.clone());
        }
    }
    out
}

/// Save an anime's preferences into the filter list. The preferences filter is replaced in
/// place (keeping its id, so the "Why?" trace still finds it), added at the end when new, and
/// removed when the preferences are empty. Other preference filters of the anime (a second
/// "[Show]", Taiga's "[Fansub]") are removed, and the anime leaves multi-anime group
/// preferences, which would otherwise fight the new filter (Taiga `SetFansubFilter`).
/// Returns whether the list changed.
pub fn save(
    filters: &mut Vec<Filter>,
    id: MediaId,
    prefs: &TorrentPrefs,
    lookup: &dyn AnimeLookup,
) -> bool {
    let before = filters.clone();
    let title = lookup
        .anime(id)
        .map_or_else(|| format!("Anime {}", id.0), |a| a.preferred_title.clone());
    let mut slot: Option<(usize, i64)> = None;
    let mut i = 0;
    while i < filters.len() {
        let f = &mut filters[i];
        if TorrentPrefs::from_filter(f, id).is_some() {
            if slot.is_none() {
                slot = Some((i, f.id));
                i += 1;
            } else {
                filters.remove(i);
            }
            continue;
        }
        if f.anime_ids.len() > 1
            && f.anime_ids.contains(&id)
            && f.action == FilterAction::Prefer
            && f.conditions
                .iter()
                .any(|c| c.element == Element::EpisodeGroup)
            && !prefs.is_empty()
        {
            f.anime_ids.retain(|a| *a != id);
        }
        i += 1;
    }
    match (prefs.to_filter(id, &title), slot) {
        (Some(mut f), Some((i, fid))) => {
            f.id = fid;
            filters[i] = f;
        }
        (Some(f), None) => filters.push(f),
        (None, Some((i, _))) => {
            filters.remove(i);
        }
        (None, None) => {}
    }
    *filters != before
}

/// Plain words for why the preferences filter skipped a release (Feed verdicts, 8.11.4).
pub fn skip_words(f: &Filter) -> Option<&'static str> {
    let id = *f.anime_ids.first()?;
    let p = TorrentPrefs::from_filter(f, id)?;
    Some(match p.new_episodes {
        NewEpisodes::Never => "Never download this anime",
        _ => "Not your preferred release",
    })
}

// ---- the old auto-downloader (13) ------------------------------------------------------------

/// A rule of the removed auto-downloader, as stored in `autodl_rule`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LegacyRule {
    pub enabled: bool,
    pub media_id: MediaId,
    pub destination: String,
    pub profile_id: Option<i64>,
    pub release_groups: Vec<String>,
    pub resolutions: Vec<String>,
    /// Episode type `selected` (a fixed episode list).
    pub selected_episodes: bool,
    /// Each entry holds comma-separated alternatives; entries are ANDed.
    pub additional_terms: Vec<String>,
    pub exclude_terms: Vec<String>,
    pub min_seeders: u32,
    pub min_size: String,
    pub max_size: String,
    pub custom_episode_offset: u32,
    pub providers: Vec<String>,
}

/// A condition of an auto-downloader profile.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct LegacyCondition {
    pub term: String,
    pub is_regex: bool,
    /// `score`, `block` or `require`.
    pub action: String,
}

/// A profile of the removed auto-downloader, as stored in `autodl_profile`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LegacyProfile {
    pub id: i64,
    pub name: String,
    pub global: bool,
    pub release_groups: Vec<String>,
    pub resolutions: Vec<String>,
    pub conditions: Vec<LegacyCondition>,
    pub minimum_score: i32,
    pub min_seeders: u32,
    pub min_size: String,
    pub max_size: String,
    pub delay_minutes: u32,
}

/// The rules as preferences, and what could not come along.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuleMigration {
    /// One entry per anime, in rule order.
    pub prefs: Vec<(MediaId, TorrentPrefs)>,
    /// Longest profile delay of the converted rules, in minutes (0 = none).
    pub delay_minutes: u32,
    /// Plain sentences for the notice, per anime and then general.
    pub notes: Vec<String>,
}

/// Turn auto-downloader rules into Torrent preferences (13, #165). Each enabled rule becomes
/// "Always" preferences for its anime: the first release group and resolution (the rule's own,
/// else its profiles'), single-word additional terms and the profiles' Require terms as words
/// that must appear, exclude terms and Block terms as words to leave out. Scores, regex
/// terms, seeders and size limits, fixed episode lists, episode offsets, per-rule sources and
/// folders are given up (the issue's decision); `notes` says which were in use.
pub fn migrate_rules(
    rules: &[LegacyRule],
    profiles: &[LegacyProfile],
    lookup: &dyn AnimeLookup,
) -> RuleMigration {
    let mut out = RuleMigration::default();
    let mut lost_scores = false;
    let mut lost_limits = false;
    let mut lost_sources = false;
    for r in rules {
        let title = lookup.anime(r.media_id).map_or_else(
            || format!("Anime {}", r.media_id.0),
            |a| a.preferred_title.clone(),
        );
        if !r.enabled {
            out.notes.push(format!(
                "{title}: the rule was paused, so it was not carried over."
            ));
            continue;
        }
        if out.prefs.iter().any(|(m, _)| *m == r.media_id) {
            out.notes.push(format!(
                "{title}: only the first of its rules was carried over."
            ));
            continue;
        }
        let used: Vec<&LegacyProfile> = profiles
            .iter()
            .filter(|p| p.global || Some(p.id) == r.profile_id)
            .collect();
        let first = |own: &[String], from: fn(&LegacyProfile) -> &[String]| -> Vec<String> {
            let list: Vec<String> = if own.iter().any(|g| !g.trim().is_empty()) {
                own.to_vec()
            } else {
                used.iter().flat_map(|p| from(p).iter().cloned()).collect()
            };
            list.into_iter()
                .map(|g| g.trim().to_string())
                .filter(|g| !g.is_empty())
                .collect()
        };
        let groups = first(&r.release_groups, |p| &p.release_groups);
        let resolutions = first(&r.resolutions, |p| &p.resolutions);
        let mut p = TorrentPrefs {
            group: groups.first().cloned().unwrap_or_default(),
            resolution: resolutions.first().cloned().unwrap_or_default(),
            new_episodes: NewEpisodes::Always,
            ..TorrentPrefs::default()
        };
        if groups.len() > 1 {
            out.notes.push(format!(
                "{title}: kept the group {}; filters pick one group per anime, so {} was dropped.",
                groups[0],
                groups[1..].join(", ")
            ));
        }
        if resolutions.len() > 1 {
            out.notes.push(format!(
                "{title}: kept {}; {} was dropped.",
                resolutions[0],
                resolutions[1..].join(", ")
            ));
        }
        let mut lost_terms = Vec::new();
        for t in &r.additional_terms {
            let alts: Vec<&str> = t
                .split(',')
                .map(str::trim)
                .filter(|a| !a.is_empty())
                .collect();
            match alts.as_slice() {
                [] => {}
                [one] => p.require.push(one.to_string()),
                _ => lost_terms.push(t.trim().to_string()),
            }
        }
        for t in &r.exclude_terms {
            p.exclude.extend(
                t.split(',')
                    .map(str::trim)
                    .filter(|a| !a.is_empty())
                    .map(String::from),
            );
        }
        for c in used.iter().flat_map(|p| p.conditions.iter()) {
            let term = c.term.trim();
            if term.is_empty() {
                continue;
            }
            match c.action.as_str() {
                _ if c.is_regex && c.action != "score" => lost_terms.push(term.to_string()),
                "block" => p.exclude.push(term.to_string()),
                "require" => p.require.push(term.to_string()),
                _ => lost_scores = true,
            }
        }
        if !lost_terms.is_empty() {
            out.notes.push(format!(
                "{title}: these terms could not become words and were dropped: {}.",
                lost_terms.join("; ")
            ));
        }
        if r.selected_episodes {
            out.notes.push(format!(
                "{title}: the rule only wanted some episodes; now every new episode counts."
            ));
        }
        if r.custom_episode_offset > 0 {
            out.notes.push(format!(
                "{title}: the episode offset was dropped; Seiton numbers episodes itself."
            ));
        }
        lost_scores |= used.iter().any(|p| p.minimum_score != 0);
        lost_limits |= r.min_seeders > 0
            || !r.min_size.trim().is_empty()
            || !r.max_size.trim().is_empty()
            || used.iter().any(|p| {
                p.min_seeders > 0 || !p.min_size.trim().is_empty() || !p.max_size.trim().is_empty()
            });
        lost_sources |= !r.providers.is_empty();
        out.delay_minutes = out
            .delay_minutes
            .max(used.iter().map(|p| p.delay_minutes).max().unwrap_or(0));
        out.prefs.push((r.media_id, p.normalized()));
    }
    if lost_scores {
        out.notes.push(
            "Scores and minimum scores are gone: your Prefer filters now pick the best release."
                .into(),
        );
    }
    if lost_limits {
        out.notes.push(
            "Seeder and size limits were not carried over; add Seeders or File size filters if you \
             need them."
                .into(),
        );
    }
    if lost_sources {
        out.notes.push(
            "Per-rule sources are gone: every check uses your feed and its search source.".into(),
        );
    }
    out
}

/// The "Wait for a better release" choice (11.0) for a profile delay: the shortest option that
/// waits at least as long, at most 6 hours.
pub fn wait_option(delay_minutes: u32) -> u32 {
    const OPTIONS: [u32; 5] = [15, 30, 60, 120, 360];
    if delay_minutes == 0 {
        return 0;
    }
    OPTIONS
        .into_iter()
        .find(|o| *o >= delay_minutes)
        .unwrap_or(360)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::{EvalCtx, Filter as F, run_filters};
    use crate::model::{
        AnimeView, ExaminedItem, ItemState, MyStatus, ParsedRelease, SnapshotLookup, TorrentItem,
    };

    /// Both filter passes over releases of one anime; the states in title order.
    fn run_filters_for_test(
        titles: &[&str],
        id: MediaId,
        filters: &[Filter],
        lookup: &SnapshotLookup,
    ) -> Vec<(String, ItemState)> {
        let mut feed: Vec<ExaminedItem> = titles
            .iter()
            .enumerate()
            .map(|(k, t)| ExaminedItem {
                item: TorrentItem {
                    key: format!("k{k}"),
                    title: t.to_string(),
                    ..Default::default()
                },
                parsed: ParsedRelease::parse(t),
                media_id: Some(id),
                episode: None,
                category: crate::model::TorrentCategory::Anime,
                new_episode: false,
                state: ItemState::Blank,
                trace: Vec::new(),
                decision: None,
            })
            .collect();
        let ctx = EvalCtx { lookup, user: "" };
        run_filters(&mut feed, filters, false, &ctx, false);
        run_filters(&mut feed, filters, true, &ctx, false);
        feed.into_iter().map(|i| (i.item.title, i.state)).collect()
    }

    fn lookup() -> SnapshotLookup {
        let mut l = SnapshotLookup::default();
        for (id, title, status) in [
            (1, "Oshi no Ko", MyStatus::Watching),
            (2, "Frieren", MyStatus::OnHold),
        ] {
            l.anime.insert(
                MediaId(id),
                AnimeView {
                    id: MediaId(id),
                    preferred_title: title.into(),
                    my_status: status,
                    ..AnimeView::default()
                },
            );
        }
        l
    }

    fn prefs(group: &str, res: &str, mode: NewEpisodes) -> TorrentPrefs {
        TorrentPrefs {
            group: group.into(),
            resolution: res.into(),
            exclude: vec!["HEVC".into()],
            require: vec![],
            new_episodes: mode,
        }
    }

    #[test]
    fn every_mode_round_trips_through_its_filter() {
        for mode in NewEpisodes::ALL {
            let p = prefs("SubsPlease", "1080p", mode).normalized();
            let f = p.to_filter(MediaId(1), "Oshi no Ko").unwrap();
            assert_eq!(f.name, "[Show] Oshi no Ko");
            assert_eq!(f.anime_ids, [MediaId(1)]);
            assert_eq!(TorrentPrefs::from_filter(&f, MediaId(1)), Some(p.clone()));
            assert_eq!(TorrentPrefs::from_filter(&f, MediaId(2)), None);
        }
        assert!(TorrentPrefs::default().to_filter(MediaId(1), "x").is_none());
        // Never drops the release choice.
        let never = prefs("SubsPlease", "1080p", NewEpisodes::Never).normalized();
        assert!(!never.picks_release());
    }

    #[test]
    fn a_taiga_fansub_filter_reads_as_always() {
        let mut filters = Vec::new();
        assert!(crate::filter::set_fansub_filter(
            &mut filters,
            MediaId(1),
            "Erai-raws",
            "720p",
            &lookup()
        ));
        let found = find(&filters, MediaId(1));
        assert_eq!(found.index, Some(0));
        assert_eq!(found.prefs.group, "Erai-raws");
        assert_eq!(found.prefs.resolution, "720p");
        assert_eq!(found.prefs.new_episodes, NewEpisodes::Always);
        // Saving replaces it with a "[Show]" filter in the same place, keeping the id.
        filters[0].id = 7;
        let p = TorrentPrefs {
            group: "SubsPlease".into(),
            ..TorrentPrefs::default()
        };
        assert!(save(&mut filters, MediaId(1), &p, &lookup()));
        assert_eq!(filters.len(), 1);
        assert_eq!(filters[0].id, 7);
        assert_eq!(filters[0].name, "[Show] Oshi no Ko");
        assert!(!save(&mut filters, MediaId(1), &p, &lookup()));
        // Empty preferences remove the filter.
        assert!(save(
            &mut filters,
            MediaId(1),
            &TorrentPrefs::default(),
            &lookup()
        ));
        assert!(filters.is_empty());
    }

    #[test]
    fn saving_leaves_shared_group_filters_and_lists_the_others() {
        let mut filters = vec![
            F {
                name: "Groups".into(),
                action: FilterAction::Prefer,
                anime_ids: vec![MediaId(1), MediaId(2)],
                conditions: vec![Condition::new(Element::EpisodeGroup, Operator::Equals, "A")],
                ..F::default()
            },
            F {
                name: "Skip Oshi".into(),
                conditions: vec![Condition::new(Element::MetaId, Operator::Equals, "1")],
                ..F::default()
            },
        ];
        let p = prefs("B", "", NewEpisodes::LikeOthers);
        assert!(save(&mut filters, MediaId(1), &p, &lookup()));
        assert_eq!(filters[0].anime_ids, [MediaId(2)]);
        let found = find(&filters, MediaId(1));
        assert_eq!(found.index, Some(2));
        assert_eq!(found.others, ["Skip Oshi"]);
    }

    /// Feed states for releases of anime 1 (watching) and 2 (on hold) under the default
    /// filters plus preferences.
    fn states(p: &TorrentPrefs, id: MediaId) -> Vec<(String, ItemState)> {
        let mut filters = crate::filter::default_filters();
        save(&mut filters, id, p, &lookup());
        let titles = [
            "[SubsPlease] Show - 05 (1080p) [AAAAAAAA].mkv",
            "[SubsPlease] Show - 05 (720p) [BBBBBBBB].mkv",
            "[Erai-raws] Show - 05 [1080p][HEVC].mkv",
        ];
        run_filters_for_test(&titles, id, &filters, &lookup())
    }

    #[test]
    fn like_my_other_anime_only_picks_the_release() {
        let p = prefs("SubsPlease", "1080p", NewEpisodes::LikeOthers);
        let watching = states(&p, MediaId(1));
        assert_eq!(watching[0].1, ItemState::Selected);
        assert!(watching[1].1.is_discarded() && watching[2].1.is_discarded());
        // On hold: no Select filter picks it, and the preferences do not either.
        let on_hold = states(&p, MediaId(2));
        assert!(on_hold.iter().all(|(_, s)| *s != ItemState::Selected));
    }

    #[test]
    fn always_selects_the_preferred_release_and_never_skips_everything() {
        let p = prefs("SubsPlease", "1080p", NewEpisodes::Always);
        let on_hold = states(&p, MediaId(2));
        assert_eq!(on_hold[0].1, ItemState::Selected);
        assert!(on_hold[1].1.is_discarded() && on_hold[2].1.is_discarded());
        let never = states(
            &TorrentPrefs {
                new_episodes: NewEpisodes::Never,
                ..TorrentPrefs::default()
            },
            MediaId(1),
        );
        assert!(never.iter().all(|(_, s)| s.is_discarded()));
    }

    #[test]
    fn rules_become_preferences() {
        let profiles = vec![
            LegacyProfile {
                id: 1,
                global: true,
                resolutions: vec!["1080p".into(), "720p".into()],
                conditions: vec![
                    LegacyCondition {
                        term: "Batch".into(),
                        action: "block".into(),
                        ..Default::default()
                    },
                    LegacyCondition {
                        term: "v2".into(),
                        action: "score".into(),
                        ..Default::default()
                    },
                ],
                delay_minutes: 20,
                ..Default::default()
            },
            LegacyProfile {
                id: 2,
                release_groups: vec!["Ignored".into()],
                ..Default::default()
            },
        ];
        let rules = vec![
            LegacyRule {
                enabled: true,
                media_id: MediaId(1),
                release_groups: vec!["SubsPlease".into(), "Erai-raws".into()],
                additional_terms: vec!["Multi-Subs".into(), "ENG, English".into()],
                exclude_terms: vec!["HEVC, x265".into()],
                ..Default::default()
            },
            LegacyRule {
                enabled: true,
                media_id: MediaId(1),
                ..Default::default()
            },
            LegacyRule {
                enabled: false,
                media_id: MediaId(2),
                ..Default::default()
            },
        ];
        let m = migrate_rules(&rules, &profiles, &lookup());
        assert_eq!(m.prefs.len(), 1);
        let (id, p) = &m.prefs[0];
        assert_eq!(*id, MediaId(1));
        assert_eq!(p.group, "SubsPlease");
        assert_eq!(p.resolution, "1080p");
        assert_eq!(p.require, ["Multi-Subs"]);
        assert_eq!(p.exclude, ["HEVC", "x265", "Batch"]);
        assert_eq!(p.new_episodes, NewEpisodes::Always);
        assert_eq!(m.delay_minutes, 20);
        let notes = m.notes.join("\n");
        for part in [
            "Erai-raws was dropped",
            "720p was dropped",
            "ENG, English",
            "only the first of its rules",
            "Frieren: the rule was paused",
            "Scores and minimum scores",
        ] {
            assert!(notes.contains(part), "{part} missing from {notes}");
        }
        assert_eq!(wait_option(m.delay_minutes), 30);
        assert_eq!(wait_option(0), 0);
        assert_eq!(wait_option(5000), 360);
    }
}
