//! What the Feed says about its items (8.11.4, #165): which one ranks first, and why the rest is
//! not selected. The filters decide; downloads follow the Schedule ([`crate::follow`]).

use crate::filter::{
    Element, EvalCtx, Filter, FilterAction, MatchMode, Operator, RankOrder, condition_text,
    prefer_score, rank_values,
};
use crate::model::{AnimeLookup, Decision, ExaminedItem, ItemState};

/// Release order for one episode (7.7a): prefer filters matched, then the Rank filters in list
/// order (#194), then seeders (unknown lowest).
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Rank {
    pub prefer: u32,
    /// [`rank_values`].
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

// ---- Feed verdicts (8.11.4) -------------------------------------------------------------------

/// What the filters say about one feed item, in the words of the Feed's verdict column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Selected,
    /// Not selected, with the reason ([`reason_label`]).
    Skipped(String),
    /// Another selected release of the same episode ranks higher (7.7a, #194), with the reason
    /// ([`reason_label`]).
    Outranked(String),
}

/// The verdict of every feed item, in feed order.
pub fn verdicts(feed: &[ExaminedItem], filters: &[Filter]) -> Vec<Verdict> {
    feed.iter()
        .map(|it| {
            if it.state == ItemState::Selected {
                return Verdict::Selected;
            }
            let reason = reason_label(it.decision.as_ref(), filters);
            match it.decision {
                Some(Decision::OtherRelease | Decision::RankedLower { .. }) => {
                    Verdict::Outranked(reason)
                }
                _ => Verdict::Skipped(reason),
            }
        })
        .collect()
}

// ---- reasons and the check summary --------------------------------------------------------

/// [`reason_label`] for an item no filter matched.
pub const NOT_MATCHED: &str = "Not matched by any filter";

/// Short words for what left an item unselected (Feed verdicts, the check summary). Default
/// filters get plain words; other filters show their name.
pub fn reason_label(decision: Option<&Decision>, filters: &[Filter]) -> String {
    let Some(d) = decision else {
        return NOT_MATCHED.into();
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
        return Some("Already watched or in library".into());
    }
    if f.conditions.len() == 1 && f.anime_ids.is_empty() {
        let words = [
            ("0", "Not in list"),
            ("2", "Completed"),
            ("3", "Paused"),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::{Condition, default_filters, presets};
    use crate::model::{
        AnimeView, MediaId, MyStatus, ParsedRelease, SeriesStatus, SnapshotLookup, TorrentItem,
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

    #[test]
    fn preferences_read_as_plain_words() {
        let prefs = crate::prefs::TorrentPrefs {
            group: "Judas".into(),
            resolution: "720p".into(),
            ..Default::default()
        };
        let f = prefs.to_filter(MediaId(1), "Show").unwrap();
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
        assert_eq!(by_name("Skip dropped"), "Dropped");
        assert_eq!(by_name("Skip and dim anime not in list"), "Not in list");
        assert_eq!(
            by_name("Skip watched and downloaded"),
            "Already watched or in library"
        );
        assert_eq!(by_name("Select watching"), "Select watching");
        assert_eq!(reason_label(None, &filters), "Not matched by any filter");
        assert_eq!(
            reason_label(Some(&Decision::OtherRelease), &filters),
            "Another release picked"
        );
        let bad = presets()
            .into_iter()
            .find(|p| p.filter.name == "Skip bad video formats")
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
    fn filters_read_as_sentences() {
        let l = lookup();
        let watched = default_filters()
            .into_iter()
            .find(|f| filter_words(f).as_deref() == Some("Already watched or in library"))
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
        let mut ranked = item("a", 1, 5, Some(3));
        ranked.state = ItemState::Blank;
        ranked.decision = Some(Decision::RankedLower {
            id: 4,
            name: "Prefer high-resolution files".into(),
        });
        let mut other = ranked.clone();
        other.decision = Some(Decision::OtherRelease);
        let v = verdicts(&[ranked, other], &[]);
        assert_eq!(
            v,
            [
                Verdict::Outranked("Ranked lower: Prefer high-resolution files".into()),
                Verdict::Outranked("Another release picked".into()),
            ]
        );
    }
}
