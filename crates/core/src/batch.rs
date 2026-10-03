//! Batch edits over several list entries (MEDIA-06, Taiga's multi-selection "Edit" menu).

use crate::anime::Anime;
use crate::date::FuzzyDate;
use crate::edit::entry_with_episode_watched;
use crate::entry::ListEntry;
use crate::enums::ListStatus;

/// One batch operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BatchEdit {
    /// Date started: clear.
    ClearStarted,
    /// Date started: set to the date the anime started airing.
    StartedFromAiring,
    /// Date started: set to a picked date.
    SetStarted(FuzzyDate),
    /// Date completed: clear.
    ClearCompleted,
    /// Date completed: set to the date the anime finished airing.
    CompletedFromAiring,
    /// Date completed: set to the entry's last update (local date).
    CompletedFromLastUpdate,
    /// Date completed: set to a picked date.
    SetCompleted(FuzzyDate),
    /// Episodes watched (clamped to the total when known).
    Episode(u32),
    Notes(String),
    /// Internal 0-100 score.
    Score(u8),
    Status(ListStatus),
}

/// Apply `edit` to one entry. `today` is the user's local date; `updated_local` is the local
/// date of `entry.updated_at` (empty when never updated). Returns `None` when nothing changes
/// (so no update is queued).
pub fn apply_batch(
    edit: &BatchEdit,
    anime: &Anime,
    entry: &ListEntry,
    today: FuzzyDate,
    updated_local: FuzzyDate,
) -> Option<ListEntry> {
    let mut e = entry.clone();
    match edit {
        BatchEdit::ClearStarted => e.started_at = FuzzyDate::EMPTY,
        BatchEdit::StartedFromAiring => {
            if anime.start_date.is_empty() {
                return None;
            }
            e.started_at = anime.start_date;
        }
        BatchEdit::SetStarted(d) => e.started_at = *d,
        BatchEdit::ClearCompleted => e.completed_at = FuzzyDate::EMPTY,
        BatchEdit::SetCompleted(d) => e.completed_at = *d,
        BatchEdit::CompletedFromAiring => {
            if anime.end_date.is_empty() {
                return None;
            }
            e.completed_at = anime.end_date;
        }
        BatchEdit::CompletedFromLastUpdate => {
            if updated_local.is_empty() {
                return None;
            }
            e.completed_at = updated_local;
        }
        BatchEdit::Episode(n) => {
            let n = anime.total_episodes().map_or(*n, |t| (*n).min(t));
            // Same rules as a single progress edit: going forward applies Taiga's
            // start/finish/status side effects, going back only lowers the count.
            e = if n > entry.progress {
                entry_with_episode_watched(anime, Some(entry), n, today)
            } else {
                let mut e = entry.clone();
                e.progress = n;
                e
            };
        }
        BatchEdit::Notes(n) => e.notes = n.trim().to_owned(),
        BatchEdit::Score(s) => e.score = (*s).min(100),
        BatchEdit::Status(status) => {
            e.status = *status;
            if *status == ListStatus::Completed {
                if let Some(t) = anime.total_episodes() {
                    e.progress = t;
                }
                if e.completed_at.is_empty() {
                    e.completed_at = today;
                }
            }
            if *status == ListStatus::Current && e.started_at.is_empty() {
                e.started_at = today;
            }
        }
    }
    (e != *entry).then_some(e)
}

/// The value every entry shares, if they all agree (for the radio marks of the Score and
/// Status submenus).
pub fn common_value<T: PartialEq + Copy>(values: impl IntoIterator<Item = T>) -> Option<T> {
    let mut it = values.into_iter();
    let first = it.next()?;
    it.all(|v| v == first).then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enums::MediaFormat;
    use crate::ids::AnimeId;

    fn anime() -> Anime {
        let mut a = Anime::new(AnimeId(1));
        a.format = Some(MediaFormat::Tv);
        a.episodes = Some(12);
        a.start_date = FuzzyDate::new(2024, 1, 6);
        a.end_date = FuzzyDate::new(2024, 3, 23);
        a
    }

    fn entry() -> ListEntry {
        let mut e = ListEntry::new(AnimeId(1));
        e.status = ListStatus::Current;
        e.progress = 3;
        e.started_at = FuzzyDate::new(2024, 1, 10);
        e.updated_at = 1_700_000_000;
        e
    }

    const TODAY: FuzzyDate = FuzzyDate {
        year: 2024,
        month: 6,
        day: 1,
    };
    const UPDATED: FuzzyDate = FuzzyDate {
        year: 2023,
        month: 11,
        day: 14,
    };

    fn run(edit: BatchEdit) -> Option<ListEntry> {
        apply_batch(&edit, &anime(), &entry(), TODAY, UPDATED)
    }

    #[test]
    fn dates() {
        let d = FuzzyDate::new(2023, 5, 17);
        assert_eq!(run(BatchEdit::SetStarted(d)).unwrap().started_at, d);
        assert_eq!(run(BatchEdit::SetCompleted(d)).unwrap().completed_at, d);
        assert_eq!(
            run(BatchEdit::ClearStarted).unwrap().started_at,
            FuzzyDate::EMPTY
        );
        assert_eq!(
            run(BatchEdit::StartedFromAiring).unwrap().started_at,
            FuzzyDate::new(2024, 1, 6)
        );
        assert_eq!(
            run(BatchEdit::CompletedFromAiring).unwrap().completed_at,
            FuzzyDate::new(2024, 3, 23)
        );
        assert_eq!(
            run(BatchEdit::CompletedFromLastUpdate)
                .unwrap()
                .completed_at,
            UPDATED
        );
        // Nothing to change -> None.
        assert_eq!(run(BatchEdit::ClearCompleted), None);
        let mut a = anime();
        a.start_date = FuzzyDate::EMPTY;
        a.end_date = FuzzyDate::EMPTY;
        let e = entry();
        assert_eq!(
            apply_batch(&BatchEdit::StartedFromAiring, &a, &e, TODAY, UPDATED),
            None
        );
        assert_eq!(
            apply_batch(&BatchEdit::CompletedFromAiring, &a, &e, TODAY, UPDATED),
            None
        );
        assert_eq!(
            apply_batch(
                &BatchEdit::CompletedFromLastUpdate,
                &a,
                &e,
                TODAY,
                FuzzyDate::EMPTY
            ),
            None
        );
    }

    #[test]
    fn episodes() {
        let e = run(BatchEdit::Episode(5)).unwrap();
        assert_eq!(e.progress, 5);
        assert_eq!(e.status, ListStatus::Current);
        // Past the total: clamped, completed with today's date.
        let e = run(BatchEdit::Episode(99)).unwrap();
        assert_eq!(e.progress, 12);
        assert_eq!(e.status, ListStatus::Completed);
        assert_eq!(e.completed_at, TODAY);
        // Backwards only lowers the count.
        let e = run(BatchEdit::Episode(1)).unwrap();
        assert_eq!(e.progress, 1);
        assert_eq!(e.status, ListStatus::Current);
        assert_eq!(run(BatchEdit::Episode(3)), None);
    }

    #[test]
    fn notes_score_status() {
        assert_eq!(run(BatchEdit::Notes("  hi ".into())).unwrap().notes, "hi");
        assert_eq!(run(BatchEdit::Notes(String::new())), None);
        assert_eq!(run(BatchEdit::Score(70)).unwrap().score, 70);
        assert_eq!(run(BatchEdit::Score(200)).unwrap().score, 100);
        let e = run(BatchEdit::Status(ListStatus::Completed)).unwrap();
        assert_eq!((e.progress, e.completed_at), (12, TODAY));
        assert_eq!(run(BatchEdit::Status(ListStatus::Current)), None);
        let mut p = entry();
        p.status = ListStatus::Planning;
        p.started_at = FuzzyDate::EMPTY;
        let e = apply_batch(
            &BatchEdit::Status(ListStatus::Current),
            &anime(),
            &p,
            TODAY,
            UPDATED,
        )
        .unwrap();
        assert_eq!(e.started_at, TODAY);
    }

    #[test]
    fn common() {
        assert_eq!(common_value([1, 1, 1]), Some(1));
        assert_eq!(common_value([1, 2]), None);
        assert_eq!(common_value(Vec::<u8>::new()), None);
    }
}
