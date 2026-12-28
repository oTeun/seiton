//! The Schedule's past (#435): which anime of the list to ask for, a stretch of 13 weeks at a
//! time, and what of it is still missing.

use crate::caches::SCHEDULE_PAST_SECS;
use seiton_core::date::days_in_month;
use seiton_core::{AiringStatus, Anime, AnimeId, FuzzyDate, ListStatus};
use seiton_store::PastAiring;
use std::collections::BTreeMap;

const DAY: i64 = 86_400;
/// The past is fetched in stretches of this long, so that flicking through weeks is one request.
const BLOCK_SECS: i64 = 91 * DAY;
/// Dates can be off: a finale is delayed, a premiere is shown early.
const MARGIN_SECS: i64 = 14 * DAY;

/// The number of the stretch holding `at`.
pub fn past_block(at: i64) -> i64 {
    at.div_euclid(BLOCK_SECS)
}

/// Where stretch `block` starts and ends.
pub(crate) fn block_range(block: i64) -> (i64, i64) {
    (block * BLOCK_SECS, (block + 1) * BLOCK_SECS)
}

/// From here on the last refresh covers the schedule; before it are the stretches of the past.
/// Without a refresh yet it moves once a day, or every look would find a little more missing.
pub fn past_until(fetched: Option<i64>, now: i64) -> i64 {
    fetched.unwrap_or(now.div_euclid(DAY) * DAY).min(now) - SCHEDULE_PAST_SECS
}

/// The first or the last day a date with parts unknown can be, in unix seconds.
fn bound(date: &FuzzyDate, last: bool) -> Option<i64> {
    if date.year == 0 {
        return None;
    }
    let mut d = *date;
    if d.month == 0 {
        d.month = if last { 12 } else { 1 };
        d.day = 0;
    }
    if d.day == 0 {
        d.day = if last {
            days_in_month(d.year.into(), d.month.into()) as u8
        } else {
            1
        };
    }
    d.to_days().map(|days| days * DAY)
}

/// Whether an anime can have had episodes in `[from, to)`, by its dates. Yes when unknown.
pub(crate) fn can_air(anime: Option<&Anime>, from: i64, to: i64) -> bool {
    let Some(a) = anime else { return true };
    let ended = matches!(
        a.status,
        Some(AiringStatus::Finished | AiringStatus::Cancelled)
    )
    .then(|| bound(&a.end_date, true))
    .flatten()
    .is_some_and(|end| end + MARGIN_SECS < from);
    let later = bound(&a.start_date, false).is_some_and(|start| start - MARGIN_SECS >= to);
    !ended && !later
}

/// The statuses whose past episodes the Schedule has: a finished show stays where it aired.
pub(crate) fn in_past(status: ListStatus) -> bool {
    matches!(
        status,
        ListStatus::Current | ListStatus::Planning | ListStatus::Repeating | ListStatus::Completed
    )
}

/// The anime of `list` that stretch `block` was not fetched for yet. `until`: [`past_until`].
pub fn past_missing<'a>(
    past: &BTreeMap<i64, PastAiring>,
    block: i64,
    until: i64,
    list: impl Iterator<Item = (AnimeId, ListStatus, Option<&'a Anime>)>,
) -> Vec<AnimeId> {
    let (from, end) = block_range(block);
    let needed = end.min(until);
    if needed <= from {
        return Vec::new();
    }
    let done = past.get(&block).filter(|p| p.until >= needed);
    list.filter(|(id, status, anime)| {
        in_past(*status)
            && anime.is_none_or(|a| a.status != Some(AiringStatus::NotYetReleased))
            && can_air(*anime, from, needed)
            && done.is_none_or(|p| !p.ids.contains(&id.0))
    })
    .map(|(id, ..)| id)
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anime(id: u32, start: FuzzyDate, end: FuzzyDate) -> Anime {
        let mut a = Anime::new(AnimeId(id));
        a.start_date = start;
        a.end_date = end;
        a.status = Some(AiringStatus::Finished);
        a
    }

    #[test]
    fn only_shows_that_can_have_aired_are_asked_for() {
        let day = |y, m, d| FuzzyDate::new(y, m, d).to_days().unwrap() * DAY;
        let (from, to) = (day(2026, 7, 1), day(2026, 10, 1));
        let aired = |start, end| can_air(Some(&anime(1, start, end)), from, to);
        let d = FuzzyDate::new;
        assert!(aired(d(2026, 4, 5), d(2026, 7, 2)));
        assert!(aired(d(2026, 9, 28), d(2026, 12, 20)));
        assert!(!aired(d(2026, 1, 5), d(2026, 3, 28)), "ended before");
        assert!(!aired(d(2027, 1, 5), d(2027, 3, 28)), "started after");
        assert!(aired(d(2026, 0, 0), d(2026, 0, 0)), "any day of the year");
        assert!(!aired(d(2025, 0, 0), d(2025, 0, 0)));
        assert!(aired(FuzzyDate::EMPTY, FuzzyDate::EMPTY));
        assert!(can_air(None, from, to));
        let mut a = anime(1, d(2026, 1, 5), d(2026, 3, 28));
        a.status = Some(AiringStatus::Releasing);
        assert!(can_air(Some(&a), from, to), "the end is only planned");
    }

    #[test]
    fn a_stretch_is_missing_until_it_was_fetched_for_every_show() {
        let list = [
            (AnimeId(1), ListStatus::Current),
            (AnimeId(2), ListStatus::Completed),
            (AnimeId(3), ListStatus::Dropped),
            (AnimeId(4), ListStatus::Paused),
        ];
        let missing = |past: &BTreeMap<i64, PastAiring>, block, until| -> Vec<u32> {
            let list = list.iter().map(|(id, status)| (*id, *status, None));
            let ids = past_missing(past, block, until, list);
            ids.iter().map(|id| id.0).collect()
        };
        let until = 10 * BLOCK_SECS + 5 * DAY;
        let mut past = BTreeMap::new();
        assert_eq!(missing(&past, 9, until), [1, 2]);
        assert_eq!(missing(&past, 10, until), [1, 2]);
        assert!(missing(&past, 11, until).is_empty(), "the refresh has it");

        let fetched = |until, ids: &[u32]| PastAiring {
            until,
            ids: ids.iter().copied().collect(),
        };
        past.insert(9, fetched(10 * BLOCK_SECS, &[1]));
        past.insert(10, fetched(until, &[1, 2]));
        assert_eq!(missing(&past, 9, until), [2], "a show added since");
        assert!(missing(&past, 10, until).is_empty());
        // Seiton was closed for weeks: the refresh starts later than this stretch goes.
        assert_eq!(missing(&past, 10, until + 20 * DAY), [1, 2]);
    }
}
