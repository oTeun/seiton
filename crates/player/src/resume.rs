//! Resume positions (#146): when to save where playback of an episode stopped, and where to
//! start it again. Pure; the app writes the rows to the store.

/// Positions before the first minute are not worth resuming.
pub const MIN_SECS: f64 = 60.0;
/// While playing, save at most once per this much playback.
pub const SAVE_EVERY_SECS: f64 = 10.0;
/// Resume this far before the saved position, to pick the scene up again.
pub const REWIND_SECS: f64 = 5.0;

/// What to do with the saved position of the playing episode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Save {
    /// Nothing changed enough.
    Keep,
    /// Write the current position.
    Write,
    /// Delete the row: the episode counts as watched, or playback is back in the first minute.
    Forget,
}

/// Throttles the position writes of one playing file.
#[derive(Clone, Copy, Debug, Default)]
pub struct ResumeTracker {
    written: Option<f64>,
    forgotten: bool,
}

impl ResumeTracker {
    /// mpv reported `time_pos` of `duration`. `force` on pause and close, which always write;
    /// `watched_percent` is the list update threshold (the episode then counts as watched).
    pub fn update(
        &mut self,
        time_pos: f64,
        duration: f64,
        force: bool,
        watched_percent: u8,
    ) -> Save {
        if !time_pos.is_finite() || !duration.is_finite() || duration <= 0.0 || time_pos < 0.0 {
            return Save::Keep;
        }
        let watched = time_pos / duration * 100.0 >= f64::from(watched_percent);
        let save = if watched || (force && time_pos < MIN_SECS) {
            Save::Forget
        } else if time_pos < MIN_SECS {
            Save::Keep
        } else {
            match self.written {
                Some(w) if !force && (time_pos - w).abs() < SAVE_EVERY_SECS => Save::Keep,
                _ => Save::Write,
            }
        };
        match save {
            Save::Write => {
                self.written = Some(time_pos);
                self.forgotten = false;
            }
            // One delete is enough.
            Save::Forget if self.forgotten => return Save::Keep,
            Save::Forget => {
                self.written = None;
                self.forgotten = true;
            }
            Save::Keep => {}
        }
        save
    }
}

/// Where to start an episode saved at `position_secs`, or `None` to play it from the start.
/// A saved position belongs to the file it came from: when the file size changed (another
/// release), it is not used. A size of 0 is unknown and matches anything.
pub fn start_at(position_secs: f64, saved_size: u64, file_size: u64) -> Option<f64> {
    if saved_size != 0 && file_size != 0 && saved_size != file_size {
        return None;
    }
    (position_secs.is_finite() && position_secs >= MIN_SECS)
        .then(|| (position_secs - REWIND_SECS).max(0.0))
}

/// Whole minutes left of an episode stopped at `position_secs`, rounded up; `None` when the
/// length is unknown.
pub fn minutes_left(position_secs: f64, duration_secs: f64) -> Option<u32> {
    let left = duration_secs - position_secs;
    (left.is_finite() && duration_secs > 0.0 && left > 0.0).then(|| (left / 60.0).ceil() as u32)
}

/// "12:34" or "1:02:03", for "Resume at" labels.
pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_are_throttled_and_forced_on_pause() {
        let mut t = ResumeTracker::default();
        assert_eq!(t.update(30.0, 1440.0, false, 80), Save::Keep);
        assert_eq!(t.update(61.0, 1440.0, false, 80), Save::Write);
        assert_eq!(t.update(65.0, 1440.0, false, 80), Save::Keep);
        assert_eq!(t.update(71.5, 1440.0, false, 80), Save::Write);
        // Pause and close write at once.
        assert_eq!(t.update(73.0, 1440.0, true, 80), Save::Write);
        // A seek back is a change too.
        assert_eq!(t.update(300.0, 1440.0, false, 80), Save::Write);
    }

    #[test]
    fn watched_or_restarted_episodes_forget_once() {
        let mut t = ResumeTracker::default();
        assert_eq!(t.update(600.0, 1440.0, false, 80), Save::Write);
        assert_eq!(t.update(1200.0, 1440.0, false, 80), Save::Forget);
        assert_eq!(t.update(1201.0, 1440.0, false, 80), Save::Keep);
        assert_eq!(t.update(1300.0, 1440.0, true, 80), Save::Keep);
        // Seeking back below the threshold saves again.
        assert_eq!(t.update(700.0, 1440.0, false, 80), Save::Write);
        // Closed in the first minute ("Play from the start" and stop): forget the old spot.
        let mut t = ResumeTracker::default();
        assert_eq!(t.update(20.0, 1440.0, true, 80), Save::Forget);
        // Bad input from mpv changes nothing.
        let mut t = ResumeTracker::default();
        assert_eq!(t.update(f64::NAN, 1440.0, true, 80), Save::Keep);
        assert_eq!(t.update(100.0, 0.0, true, 80), Save::Keep);
    }

    #[test]
    fn minutes_left_round_up() {
        assert_eq!(minutes_left(800.0, 1440.0), Some(11));
        assert_eq!(minutes_left(1439.0, 1440.0), Some(1));
        assert_eq!(minutes_left(800.0, 0.0), None);
        assert_eq!(minutes_left(1500.0, 1440.0), None);
        assert_eq!(minutes_left(f64::NAN, 1440.0), None);
    }

    #[test]
    fn resume_start_rewinds_and_checks_the_file() {
        assert_eq!(start_at(760.0, 350, 350), Some(755.0));
        assert_eq!(start_at(760.0, 0, 350), Some(755.0));
        assert_eq!(start_at(760.0, 350, 0), Some(755.0));
        assert_eq!(start_at(760.0, 350, 351), None);
        assert_eq!(start_at(30.0, 350, 350), None);
        assert_eq!(start_at(f64::INFINITY, 0, 0), None);
    }

    #[test]
    fn clock_labels() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(755.4), "12:35");
        assert_eq!(clock(3723.0), "1:02:03");
        assert_eq!(clock(-5.0), "0:00");
    }
}
