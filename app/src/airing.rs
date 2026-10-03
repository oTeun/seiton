//! AIR-06: which cached airing rows deserve a "new episode" notification, and when to look
//! again. Pure; the timer that drives it lives in `system.rs`.

use std::collections::HashMap;

use seiton_core::AnimeId;
use seiton_store::AiringRow;

/// Never announce episodes that aired longer ago than this (Seiton was not running).
pub const BACKLOG_SECS: i64 = 6 * 3600;
/// Longest sleep between checks (the cached schedule may have been refreshed meanwhile).
pub const MAX_SLEEP_SECS: i64 = 3600;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiringPlan {
    /// (anime, episode, aired at), oldest first.
    pub due: Vec<(AnimeId, u32, i64)>,
    /// When the next tracked episode airs.
    pub next_at: Option<i64>,
}

/// Rows of tracked anime (`progress` holds Watching/Rewatching entries and their progress)
/// that aired in `(since, now]` and are not watched yet, plus the next airing time.
pub fn plan_airing(
    rows: &[AiringRow],
    progress: &HashMap<AnimeId, u32>,
    since: i64,
    now: i64,
) -> AiringPlan {
    let since = since.max(now - BACKLOG_SECS);
    let tracked = |r: &&AiringRow| progress.get(&r.anime_id).is_some_and(|p| r.episode > *p);
    let mut due: Vec<_> = rows
        .iter()
        .filter(tracked)
        .filter(|r| r.airing_at > since && r.airing_at <= now)
        .map(|r| (r.anime_id, r.episode, r.airing_at))
        .collect();
    due.sort_by_key(|d| (d.2, d.0, d.1));
    let next_at = rows
        .iter()
        .filter(tracked)
        .map(|r| r.airing_at)
        .filter(|&t| t > now)
        .min();
    AiringPlan { due, next_at }
}

/// Seconds to sleep before the next check.
pub fn sleep_secs(next_at: Option<i64>, now: i64) -> u64 {
    next_at
        .map_or(MAX_SLEEP_SECS, |t| (t - now).clamp(1, MAX_SLEEP_SECS))
        .max(1) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: u32, ep: u32, at: i64) -> AiringRow {
        AiringRow {
            anime_id: AnimeId(id),
            episode: ep,
            airing_at: at,
        }
    }

    #[test]
    fn due_rows_are_tracked_unwatched_and_in_window() {
        let now = 100_000;
        let rows = [
            row(1, 5, now - 60),     // due
            row(1, 6, now + 600),    // next
            row(2, 3, now - 30),     // already watched
            row(3, 9, now - 10),     // not tracked
            row(1, 4, now - 50_000), // older than the backlog window
            row(4, 2, now - 120),    // due
        ];
        let progress: HashMap<_, _> = [(AnimeId(1), 4), (AnimeId(2), 3), (AnimeId(4), 0)]
            .into_iter()
            .collect();
        let p = plan_airing(&rows, &progress, now - 1000, now);
        assert_eq!(
            p.due,
            [(AnimeId(4), 2, now - 120), (AnimeId(1), 5, now - 60)]
        );
        assert_eq!(p.next_at, Some(now + 600));
        // Already announced up to `now`: nothing again.
        assert!(plan_airing(&rows, &progress, now, now).due.is_empty());
    }

    #[test]
    fn sleeping_is_bounded() {
        assert_eq!(sleep_secs(None, 0), MAX_SLEEP_SECS as u64);
        assert_eq!(sleep_secs(Some(30), 0), 30);
        assert_eq!(sleep_secs(Some(-5), 0), 1);
        assert_eq!(sleep_secs(Some(999_999), 0), MAX_SLEEP_SECS as u64);
    }
}
