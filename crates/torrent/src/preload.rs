//! Pure decision policy for preloading the first half of the next episode (#415).
//!
//! Starts only after the midpoint of the current episode AND when the current episode has enough
//! buffer (complete, or >= 5 minutes ahead while downloading faster than playback). Pauses as
//! soon as the buffer drops under 2 minutes. Never runs when disabled, when automatic downloads
//! already cover the show, or when the next episode is on disk or not aired.

/// Minimum buffer ahead (seconds) required to start preloading the next episode.
pub const START_BUFFER_SECS: f64 = 5.0 * 60.0;
/// Buffer threshold (seconds) below which an active preload pauses to protect the current stream.
pub const PAUSE_BUFFER_SECS: f64 = 2.0 * 60.0;

/// Inputs describing playback & buffer state for [`decide_preload`].
#[derive(Clone, Copy, Debug)]
pub struct PreloadInput {
    pub enabled: bool,
    pub automatic_handles_it: bool,
    pub next_on_disk: bool,
    pub next_aired: bool,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub current_complete: bool,
    pub buffer_ahead_secs: f64,
    pub download_bps: u64,
    pub playback_bps: u64,
    pub currently_preloading: bool,
}

/// Action the runtime should take for preloading the next episode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreloadAction {
    /// Do not preload (or stop if not applicable).
    Idle,
    /// Start preloading the first half (only when a clear release pick exists; never asks).
    Start,
    /// Keep an active preload running.
    Continue,
    /// Pause an active preload so the current episode's buffer recovers.
    Pause,
}

/// Decide whether to start, continue, pause, or leave idle next-episode preloading (#415).
pub fn decide_preload(i: &PreloadInput) -> PreloadAction {
    if !i.enabled
        || i.automatic_handles_it
        || i.next_on_disk
        || !i.next_aired
        || !i.duration_secs.is_finite()
        || !i.position_secs.is_finite()
        || i.duration_secs <= 0.0
    {
        return PreloadAction::Idle;
    }

    // Only after the midpoint of the current episode.
    if i.position_secs < i.duration_secs * 0.5 {
        return PreloadAction::Idle;
    }

    if i.currently_preloading {
        if i.current_complete || i.buffer_ahead_secs >= PAUSE_BUFFER_SECS {
            PreloadAction::Continue
        } else {
            PreloadAction::Pause
        }
    } else {
        let healthy = i.current_complete
            || (i.buffer_ahead_secs >= START_BUFFER_SECS && i.download_bps >= i.playback_bps);
        if healthy {
            PreloadAction::Start
        } else {
            PreloadAction::Idle
        }
    }
}

/// Compute contiguous buffered seconds ahead of `pos` from normalized downloaded piece segments.
pub fn buffer_ahead_secs(segments: &[(f32, f32)], pos: f64, duration: f64) -> f64 {
    if segments.is_empty() || !pos.is_finite() || !duration.is_finite() || duration <= 0.0 {
        return 0.0;
    }
    let ratio = (pos / duration).clamp(0.0, 1.0) as f32;
    let mut covered_end = ratio;
    for &(s, e) in segments {
        if s <= covered_end + 0.002 && e > covered_end {
            covered_end = e.clamp(0.0, 1.0);
        }
    }
    f64::from((covered_end - ratio).max(0.0)) * duration
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> PreloadInput {
        PreloadInput {
            enabled: true,
            automatic_handles_it: false,
            next_on_disk: false,
            next_aired: true,
            position_secs: 800.0,
            duration_secs: 1440.0,
            current_complete: false,
            buffer_ahead_secs: 360.0,
            download_bps: 2_000_000,
            playback_bps: 1_000_000,
            currently_preloading: false,
        }
    }

    #[test]
    fn waits_for_midpoint_and_healthy_buffer() {
        let mut i = base();
        i.position_secs = 700.0; // < 720s midpoint
        assert_eq!(decide_preload(&i), PreloadAction::Idle);

        i.position_secs = 720.0;
        assert_eq!(decide_preload(&i), PreloadAction::Start);

        // Insufficient buffer ahead prevents starting.
        i.buffer_ahead_secs = 240.0;
        assert_eq!(decide_preload(&i), PreloadAction::Idle);

        // Slower than playback prevents starting unless complete.
        i.buffer_ahead_secs = 400.0;
        i.download_bps = 500_000;
        assert_eq!(decide_preload(&i), PreloadAction::Idle);

        i.current_complete = true;
        assert_eq!(decide_preload(&i), PreloadAction::Start);
    }

    #[test]
    fn pauses_when_buffer_drops_under_two_minutes() {
        let mut i = base();
        i.currently_preloading = true;
        i.buffer_ahead_secs = 150.0;
        assert_eq!(decide_preload(&i), PreloadAction::Continue);

        i.buffer_ahead_secs = 90.0;
        assert_eq!(decide_preload(&i), PreloadAction::Pause);
    }

    #[test]
    fn respects_disable_automatic_and_unaired_guards() {
        let mut i = base();
        i.enabled = false;
        assert_eq!(decide_preload(&i), PreloadAction::Idle);

        let mut i = base();
        i.automatic_handles_it = true;
        assert_eq!(decide_preload(&i), PreloadAction::Idle);

        let mut i = base();
        i.next_on_disk = true;
        assert_eq!(decide_preload(&i), PreloadAction::Idle);

        let mut i = base();
        i.next_aired = false;
        assert_eq!(decide_preload(&i), PreloadAction::Idle);
    }

    #[test]
    fn buffer_ahead_computes_contiguous_window() {
        let segs = [(0.0, 0.25), (0.25, 0.6), (0.8, 1.0)];
        // At 50% of 1000s (500s), contiguous downloaded reaches 60% (600s) -> 100s ahead.
        let ahead = buffer_ahead_secs(&segs, 500.0, 1000.0);
        assert!((ahead - 100.0).abs() < 1.0, "got {ahead}");
        // In a gap (0.65), 0s ahead.
        assert_eq!(buffer_ahead_secs(&segs, 650.0, 1000.0), 0.0);
    }
}
