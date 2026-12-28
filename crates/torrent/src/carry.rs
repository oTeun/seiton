//! What the filters said about downloads, carried over once to the groups, quality and words of
//! Settings > Torrents and to what a show has of its own (#438). Pure.

use crate::filter::{Element, Filter, FilterAction, MatchMode, Operator, presets};
use crate::follow::Show;
use crate::model::{AnimeLookup, MediaId, MyStatus};
use crate::pick::Wishes;
use crate::prefs::{self, NewEpisodes};
use std::collections::{BTreeMap, BTreeSet};

/// What came along, and what could not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CarryOver {
    pub wishes: Wishes,
    pub shows: BTreeMap<MediaId, Show>,
    /// Names of the enabled filters that no longer decide what downloads.
    pub dropped: Vec<String>,
}

fn add(list: &mut Vec<String>, word: &str) {
    let word = word.trim();
    if !word.is_empty() && !list.iter().any(|w| w.eq_ignore_ascii_case(word)) {
        list.push(word.to_string());
    }
}

/// The filters every install had, whatever their names are now.
fn is_preset(f: &Filter) -> bool {
    presets().iter().any(|p| {
        let p = &p.filter;
        let words = p
            .conditions
            .iter()
            .any(|c| c.element == Element::EpisodeVideoType);
        !words
            && f.action == p.action
            && f.conditions == p.conditions
            && f.anime_ids.is_empty()
            && (f.conditions.len() < 2 || f.match_mode == p.match_mode)
    })
}

/// Add what a filter for every anime says to `w`. `false`: it cannot be said that way.
fn general(f: &Filter, w: &mut Wishes) -> bool {
    use Element as E;
    use Operator as Op;
    let single = f.conditions.len() == 1;
    // Several conditions only add up when each of them is enough: "any" for what is wanted or
    // skipped, "all" for "not A and not B".
    let any = single || f.match_mode == MatchMode::Any;
    let all = single || f.match_mode == MatchMode::All;
    let every = |e: E, op: Op| {
        !f.conditions.is_empty()
            && f.conditions
                .iter()
                .all(|c| c.element == e && c.op == op && !c.value.contains('%'))
    };
    let values = || f.conditions.iter().map(|c| c.value.as_str());
    match f.action {
        FilterAction::Prefer | FilterAction::Select
            if any && every(E::EpisodeGroup, Op::Equals) =>
        {
            values().for_each(|v| add(&mut w.groups, v));
        }
        FilterAction::Discard if all && every(E::EpisodeGroup, Op::NotEquals) => {
            values().for_each(|v| add(&mut w.groups, v));
        }
        FilterAction::Prefer if single && every(E::EpisodeVideoResolution, Op::Equals) => {
            w.quality = f.conditions[0].value.trim().to_string();
        }
        FilterAction::Discard if single && every(E::EpisodeVideoResolution, Op::NotEquals) => {
            w.quality = f.conditions[0].value.trim().to_string();
        }
        FilterAction::Discard
            if any
                && !f.conditions.is_empty()
                && f.conditions.iter().all(|c| {
                    matches!(
                        (c.element, c.op),
                        (
                            E::EpisodeGroup | E::EpisodeVideoResolution | E::EpisodeVideoType,
                            Op::Equals | Op::Contains
                        ) | (E::FileTitle, Op::Contains)
                    ) && !c.value.contains('%')
                }) =>
        {
            values().for_each(|v| add(&mut w.never, v));
        }
        _ => return false,
    }
    true
}

/// Whether the filters selected the new episodes of the shows with this status.
fn selects(filters: &[Filter], status: MyStatus) -> bool {
    let code = (status as u8).to_string();
    filters
        .iter()
        .filter(|f| f.enabled && f.anime_ids.is_empty())
        .filter(|f| matches!(f.action, FilterAction::Select | FilterAction::Prefer))
        .any(|f| {
            let mut of_status = f
                .conditions
                .iter()
                .filter(|c| c.element == Element::UserStatus)
                .peekable();
            // A filter that only names a group or a quality does not say which shows.
            of_status.peek().is_some()
                && of_status.any(|c| c.op == Operator::Equals && c.value.trim() == code)
        })
}

/// Read the filters. A show on the Schedule whose new episodes they did not select gets its
/// downloads switched off, so an update never starts one.
pub fn carry_over(filters: &[Filter], lookup: &dyn AnimeLookup) -> CarryOver {
    let mut out = CarryOver::default();
    let mut read: BTreeSet<usize> = BTreeSet::new();
    let ids: BTreeSet<MediaId> = filters
        .iter()
        .filter(|f| f.enabled)
        .flat_map(|f| f.anime_ids.iter().copied())
        .collect();
    let mut always: BTreeSet<MediaId> = BTreeSet::new();
    for id in ids {
        let found = prefs::find(filters, id);
        let mut show = Show::default();
        if let Some(ix) = found.index.filter(|ix| filters[*ix].enabled) {
            read.insert(ix);
            let p = found.prefs;
            show.downloads = p.new_episodes != NewEpisodes::Never;
            if p.new_episodes == NewEpisodes::Always {
                always.insert(id);
            }
            add(&mut show.wishes.groups, &p.group);
            show.wishes.quality = p.resolution;
            show.wishes.never = p.exclude;
            show.wishes.require = p.require;
        }
        // One group for several anime (Taiga's fansub filter).
        for (ix, f) in filters.iter().enumerate() {
            if f.enabled && f.anime_ids.len() > 1 && f.anime_ids.contains(&id) {
                let mut w = Wishes::default();
                if general(f, &mut w) && !w.groups.is_empty() {
                    read.insert(ix);
                    w.groups
                        .iter()
                        .for_each(|g| add(&mut show.wishes.groups, g));
                    always.insert(id);
                }
            }
        }
        if show != Show::default() {
            out.shows.insert(id, show);
        }
    }
    for (ix, f) in filters.iter().enumerate().filter(|(_, f)| f.enabled) {
        let known = read.contains(&ix)
            || is_preset(f)
            || (f.anime_ids.is_empty() && general(f, &mut out.wishes));
        if !known {
            out.dropped.push(f.name.clone());
        }
    }
    for id in lookup.list_ids() {
        let Some(a) = lookup.anime(id) else { continue };
        if matches!(a.my_status, MyStatus::Watching | MyStatus::PlanToWatch)
            && !always.contains(&id)
            && !selects(filters, a.my_status)
        {
            out.shows.entry(id).or_default().downloads = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::{Condition, default_filters};
    use crate::model::{AnimeView, SnapshotLookup};
    use crate::prefs::TorrentPrefs;

    const WATCHING: MediaId = MediaId(1);
    const PLANNING: MediaId = MediaId(2);

    fn lookup() -> SnapshotLookup {
        let mut l = SnapshotLookup::default();
        for (id, my_status) in [
            (WATCHING, MyStatus::Watching),
            (PLANNING, MyStatus::PlanToWatch),
            (MediaId(3), MyStatus::Completed),
        ] {
            l.insert(AnimeView {
                id,
                my_status,
                ..Default::default()
            });
        }
        l
    }

    fn filter(
        name: &str,
        action: FilterAction,
        match_mode: MatchMode,
        conditions: &[(Element, Operator, &str)],
    ) -> Filter {
        Filter {
            name: name.into(),
            action,
            match_mode,
            conditions: conditions
                .iter()
                .map(|(e, o, v)| Condition::new(*e, *o, *v))
                .collect(),
            ..Filter::default()
        }
    }

    #[test]
    fn the_default_filters_leave_everything_as_it_is() {
        assert_eq!(
            carry_over(&default_filters(), &lookup()),
            CarryOver::default()
        );
    }

    #[test]
    fn groups_quality_and_words_come_along() {
        use Element as E;
        use FilterAction as A;
        use MatchMode as M;
        use Operator as Op;
        let mut filters = default_filters();
        filters.extend([
            filter(
                "a",
                A::Prefer,
                M::All,
                &[(E::EpisodeGroup, Op::Equals, "SubsPlease")],
            ),
            filter(
                "b",
                A::Discard,
                M::All,
                &[
                    (E::EpisodeGroup, Op::NotEquals, "subsplease"),
                    (E::EpisodeGroup, Op::NotEquals, "Erai-raws"),
                ],
            ),
            filter(
                "c",
                A::Discard,
                M::Any,
                &[(E::EpisodeVideoResolution, Op::NotEquals, "1080p")],
            ),
            filter(
                "d",
                A::Discard,
                M::Any,
                &[
                    (E::FileTitle, Op::Contains, "HEVC"),
                    (E::EpisodeVideoType, Op::Contains, "AVI"),
                ],
            ),
            filter(
                "e",
                A::Discard,
                M::Any,
                &[(E::FileSize, Op::IsGreaterThan, "2 GB")],
            ),
            Filter {
                enabled: false,
                ..filter(
                    "off",
                    A::Discard,
                    M::Any,
                    &[(E::FileTitle, Op::Contains, "x")],
                )
            },
        ]);
        let c = carry_over(&filters, &lookup());
        assert_eq!(c.wishes.groups, ["SubsPlease", "Erai-raws"]);
        assert_eq!(c.wishes.quality, "1080p");
        assert_eq!(c.wishes.never, ["HEVC", "AVI"]);
        assert_eq!(c.dropped, ["e"]);
        assert!(c.shows.is_empty());
    }

    #[test]
    fn a_shows_own_preferences_come_along() {
        let l = lookup();
        let mut filters = default_filters();
        let p = TorrentPrefs {
            group: "Judas".into(),
            resolution: "720p".into(),
            exclude: vec!["Dub".into()],
            ..Default::default()
        };
        prefs::save(&mut filters, WATCHING, &p, &l);
        let never = TorrentPrefs {
            new_episodes: NewEpisodes::Never,
            ..Default::default()
        };
        prefs::save(&mut filters, PLANNING, &never, &l);
        let c = carry_over(&filters, &l);
        let own = &c.shows[&WATCHING];
        assert!(own.downloads);
        assert_eq!(
            (own.wishes.groups[0].as_str(), own.wishes.quality.as_str()),
            ("Judas", "720p")
        );
        assert_eq!(own.wishes.never, ["Dub"]);
        assert!(!c.shows[&PLANNING].downloads);
        assert!(c.dropped.is_empty());
    }

    /// Planning counts on the Schedule; a user whose filters left it out gets no downloads.
    #[test]
    fn shows_the_filters_did_not_select_stay_off() {
        let mut filters = default_filters();
        filters
            .iter_mut()
            .find(|f| f.name == "Select airing in Planning")
            .unwrap()
            .enabled = false;
        let c = carry_over(&filters, &lookup());
        assert_eq!(c.shows.len(), 1);
        assert!(!c.shows[&PLANNING].downloads);

        // Only the anime picked by hand.
        filters.retain(|f| f.action != FilterAction::Select);
        let always = TorrentPrefs {
            new_episodes: NewEpisodes::Always,
            ..Default::default()
        };
        prefs::save(&mut filters, WATCHING, &always, &lookup());
        let c = carry_over(&filters, &lookup());
        assert!(c.shows.get(&WATCHING).is_none_or(|s| s.downloads));
        assert!(!c.shows[&PLANNING].downloads);
    }
}
