//! Pure decision logic for play-while-downloading (#400, #401).
//!
//! * [`pick_clear_release`]: decides whether search results have one clear best release to start
//!   streaming immediately, or should ask the user to pick from a short list (#400).
//! * [`StreamHealthTracker`]: detects when a streaming torrent cannot keep up with playback so
//!   the UI can offer another release or a notification when ready (#401).

use std::time::{Duration, Instant};

/// One candidate torrent release evaluated for instant playback (#400).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamCandidate {
    pub title: String,
    pub group: String,
    pub quality: String,
    pub seeders: u32,
    pub matches_preferred_group: bool,
    pub matches_preferred_quality: bool,
    /// Quality + preference ranking score from the existing torrent matcher/filter.
    pub rank_score: i32,
}

/// Outcome of [`pick_clear_release`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReleasePick {
    /// One unambiguous best release (index into the input slice).
    Clear(usize),
    /// Several plausible releases; show a short list ordered best-first (indices).
    Ask(Vec<usize>),
    /// No viable release (empty or zero seeders).
    None,
}

/// Maximum number of options shown when asking the user to choose a release.
const MAX_ASK: usize = 6;

/// Decide whether `candidates` yields one clear release to start without asking (#400).
///
/// A release is "clear" when:
/// - It is the only seeded candidate, OR
/// - It is the unique seeded candidate matching the anime's saved preferred group, OR
/// - It has a decisive score lead (>= 15) over the runner-up AND healthy seeders (>= 3).
pub fn pick_clear_release(candidates: &[StreamCandidate]) -> ReleasePick {
    let mut seeded: Vec<usize> = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| c.seeders > 0)
        .map(|(i, _)| i)
        .collect();
    if seeded.is_empty() {
        return ReleasePick::None;
    }
    seeded.sort_by(|&a, &b| {
        let ca = &candidates[a];
        let cb = &candidates[b];
        cb.matches_preferred_group
            .cmp(&ca.matches_preferred_group)
            .then_with(|| {
                cb.matches_preferred_quality
                    .cmp(&ca.matches_preferred_quality)
            })
            .then_with(|| cb.rank_score.cmp(&ca.rank_score))
            .then_with(|| cb.seeders.cmp(&ca.seeders))
            .then_with(|| a.cmp(&b))
    });

    if seeded.len() == 1 {
        return ReleasePick::Clear(seeded[0]);
    }

    let best = &candidates[seeded[0]];
    let second = &candidates[seeded[1]];

    // Saved per-anime group preference picks unambiguously when only the winner matches it
    // (or wins quality within that group).
    if best.matches_preferred_group
        && (!second.matches_preferred_group
            || (best.matches_preferred_quality && !second.matches_preferred_quality))
    {
        return ReleasePick::Clear(seeded[0]);
    }

    // Decisive filter/score margin with healthy seeders.
    if best.seeders >= 3 && best.rank_score >= second.rank_score + 15 {
        return ReleasePick::Clear(seeded[0]);
    }

    seeded.truncate(MAX_ASK);
    ReleasePick::Ask(seeded)
}

/// Default assumed episode duration (24 minutes) when estimating bitrate before mpv knows it.
const DEFAULT_DURATION_SECS: f64 = 24.0 * 60.0;
/// Minimum assumed bitrate floor (250 KiB/s) so tiny test files don't treat 0 B/s as fast enough.
const MIN_BITRATE_BPS: u64 = 250 * 1024;
/// Grace period with zero live peers before warning "Too slow" (#401).
const NO_PEERS_GRACE: Duration = Duration::from_secs(12);
/// Grace period of sustained slow speed while buffering before warning "Too slow" (#401).
const SLOW_BUFFER_GRACE: Duration = Duration::from_secs(15);

/// Health status of an actively streaming episode (#401).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamHealth {
    /// Connecting or healthy enough to keep buffering normally.
    Ok,
    /// Download cannot keep up with playback; offer another release or notify-when-ready.
    TooSlow(SlowReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlowReason {
    NoPeers,
    SlowSpeed { speed_bps: u64, needed_bps: u64 },
}

/// Pure state machine tracking whether a streaming download is keeping up with playback (#401).
#[derive(Clone, Debug)]
pub struct StreamHealthTracker {
    needed_bps: u64,
    stalled_since: Option<Instant>,
    no_peers_since: Option<Instant>,
}

impl StreamHealthTracker {
    pub fn new(file_size: u64, duration_secs: Option<f64>) -> Self {
        let dur = duration_secs
            .filter(|d| d.is_finite() && *d > 30.0)
            .unwrap_or(DEFAULT_DURATION_SECS);
        let needed = ((file_size as f64) / dur).round().max(0.0) as u64;
        Self {
            needed_bps: needed.max(MIN_BITRATE_BPS),
            stalled_since: None,
            no_peers_since: None,
        }
    }

    pub fn needed_bps(&self) -> u64 {
        self.needed_bps
    }

    /// Feed a stats sample at `now`. `buffering` is true when playback is stalled waiting for data
    /// (or has not started rendering frames yet).
    pub fn update(
        &mut self,
        now: Instant,
        speed_bps: u64,
        live_peers: usize,
        finished: bool,
        buffering: bool,
    ) -> StreamHealth {
        if finished || !buffering {
            self.stalled_since = None;
            self.no_peers_since = None;
            return StreamHealth::Ok;
        }
        if live_peers == 0 {
            let since = *self.no_peers_since.get_or_insert(now);
            if now.duration_since(since) >= NO_PEERS_GRACE {
                return StreamHealth::TooSlow(SlowReason::NoPeers);
            }
        } else {
            self.no_peers_since = None;
        }

        // Below 75% of estimated playback bitrate while buffering.
        let threshold = (self.needed_bps * 3) / 4;
        if speed_bps < threshold {
            let since = *self.stalled_since.get_or_insert(now);
            if now.duration_since(since) >= SLOW_BUFFER_GRACE {
                return StreamHealth::TooSlow(SlowReason::SlowSpeed {
                    speed_bps,
                    needed_bps: self.needed_bps,
                });
            }
        } else {
            self.stalled_since = None;
        }

        StreamHealth::Ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(group: &str, seeders: u32, pref_group: bool, score: i32) -> StreamCandidate {
        StreamCandidate {
            title: format!("[{group}] Show - 01 (1080p).mkv"),
            group: group.into(),
            quality: "1080p".into(),
            seeders,
            matches_preferred_group: pref_group,
            matches_preferred_quality: true,
            rank_score: score,
        }
    }

    #[test]
    fn clear_release_handles_single_preferred_ambiguous_and_empty() {
        assert_eq!(pick_clear_release(&[]), ReleasePick::None);
        assert_eq!(
            pick_clear_release(&[cand("SubsPlease", 0, true, 100)]),
            ReleasePick::None
        );
        assert_eq!(
            pick_clear_release(&[cand("SubsPlease", 12, false, 50)]),
            ReleasePick::Clear(0)
        );
        // Saved group preference wins clearly.
        let list = vec![
            cand("Erai-raws", 40, false, 60),
            cand("SubsPlease", 20, true, 50),
        ];
        assert_eq!(pick_clear_release(&list), ReleasePick::Clear(1));
        // Close competing releases with no preference ask the user.
        let tie = vec![
            cand("SubsPlease", 30, false, 55),
            cand("Erai-raws", 25, false, 50),
        ];
        assert_eq!(pick_clear_release(&tie), ReleasePick::Ask(vec![0, 1]));
        // Decisive score margin picks clearly.
        let clear_score = vec![
            cand("SubsPlease", 30, false, 80),
            cand("Random", 5, false, 40),
        ];
        assert_eq!(pick_clear_release(&clear_score), ReleasePick::Clear(0));
    }

    #[test]
    fn stream_health_detects_no_peers_and_slow_speed() {
        // 1.44 GB / 24 min = ~1 MiB/s needed.
        let mut h = StreamHealthTracker::new(1_440 * 1024 * 1024, Some(1440.0));
        let t0 = Instant::now();
        assert_eq!(h.update(t0, 0, 0, false, true), StreamHealth::Ok);
        assert_eq!(
            h.update(t0 + Duration::from_secs(12), 0, 0, false, true),
            StreamHealth::TooSlow(SlowReason::NoPeers)
        );
        // Peers arrive but speed stays too low while buffering.
        assert_eq!(
            h.update(t0 + Duration::from_secs(13), 100_000, 4, false, true),
            StreamHealth::Ok
        );
        assert_eq!(
            h.update(t0 + Duration::from_secs(15), 100_000, 4, false, true),
            StreamHealth::TooSlow(SlowReason::SlowSpeed {
                speed_bps: 100_000,
                needed_bps: h.needed_bps(),
            })
        );
        // Once playback is no longer buffering, health resets to Ok.
        assert_eq!(
            h.update(t0 + Duration::from_secs(16), 100_000, 4, false, false),
            StreamHealth::Ok
        );
    }
}
