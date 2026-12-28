//! The countdown to the next episode on the Now Playing page (NP-01). Pure: the owner tells it
//! what goes on around it and runs the clock.
//!
//! It runs once per episode that was watched, while its owner looks at the page. Anything else
//! ends it for good: rather no countdown than an episode nobody asked for.

use std::time::{Duration, Instant};

use crate::mpv::Stop;
use crate::session::Phase;

/// How long the next episode takes to start.
pub const LENGTH: Duration = Duration::from_secs(10);
/// How long Seiton's window may take to become the active one: at the end of an episode that is
/// still mpv's.
pub const FOCUS_GRACE: Duration = Duration::from_secs(3);

/// Whether an episode counts as watched: its update was made, or it is past `percent`. What
/// became of the update (cancelled, off, not on the list) makes no difference.
pub fn watched(phase: Phase, percent: u8, position: Option<(f64, f64)>) -> bool {
    phase == Phase::Committed
        || position.is_some_and(|(at, duration)| at / duration * 100.0 >= f64::from(percent))
}

/// What the countdown depends on.
#[derive(Clone, Copy, Debug)]
pub struct Around {
    /// The Now Playing page is the one shown.
    pub page: bool,
    pub window_active: bool,
    /// The next episode is in the library.
    pub next: bool,
    /// "Update to N?" is open.
    pub question: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum State {
    #[default]
    Off,
    /// The episode is over; `found`: the next one's file is there.
    Ended {
        at: Instant,
        found: bool,
    },
    Running {
        since: Instant,
    },
}

#[derive(Clone, Debug, Default)]
pub struct Countdown {
    state: State,
    /// It was stopped, and what comes next of the same file starts no other.
    over: bool,
    /// Tells a check or clock of an earlier countdown apart.
    run: u64,
}

impl Countdown {
    /// The open episode is over, `watched` or not. At its end, or closed by its viewer who skips
    /// the outro, the next one may count down once [`Self::found`] is called with the run this
    /// returns. `None`: nothing new to look for.
    pub fn finished(&mut self, how: Stop, watched: bool, now: Instant) -> Option<u64> {
        if how == Stop::Other || !watched {
            self.stop();
            return None;
        }
        // Closing the player at the end of its file changes nothing about a countdown that runs.
        if self.over || matches!(self.state, State::Running { .. }) {
            return None;
        }
        self.run += 1;
        self.state = State::Ended {
            at: now,
            found: false,
        };
        Some(self.run)
    }

    /// The file of the next episode exists.
    pub fn found(&mut self, of: u64) {
        if let State::Ended { found, .. } = &mut self.state
            && self.run == of
        {
            *found = true;
        }
    }

    pub fn stop(&mut self) {
        self.over |= self.is_on();
        self.state = State::Off;
    }

    /// Another file, or back from the end of this one: a new chance.
    pub fn reset(&mut self) {
        self.over = false;
        self.state = State::Off;
    }

    /// It runs, or still may.
    pub fn is_on(&self) -> bool {
        self.state != State::Off
    }

    /// Something around it changed. The run, when that starts it.
    pub fn follow(&mut self, around: Around, now: Instant) -> Option<u64> {
        if !around.page || !around.next || around.question {
            self.stop();
        }
        match self.state {
            State::Ended { at, .. } if now.duration_since(at) > FOCUS_GRACE => {
                self.state = State::Off
            }
            State::Ended { found: true, .. } if around.window_active => {
                self.state = State::Running { since: now };
                return Some(self.run);
            }
            // Off to the player, maybe to close it.
            State::Running { .. } if !around.window_active => self.state = State::Off,
            _ => {}
        }
        None
    }

    /// Whether `run` still counts.
    pub fn runs(&self, run: u64) -> bool {
        self.run == run && matches!(self.state, State::Running { .. })
    }

    /// How far it is, 0..1.
    pub fn progress(&self, now: Instant) -> Option<f32> {
        match self.state {
            State::Running { since } => {
                Some((now.duration_since(since).as_secs_f32() / LENGTH.as_secs_f32()).min(1.0))
            }
            _ => None,
        }
    }

    /// Whole seconds left, as shown: 10 at the start, 1 in the last second.
    pub fn seconds_left(&self, now: Instant) -> Option<u64> {
        let State::Running { since } = self.state else {
            return None;
        };
        let left = LENGTH.saturating_sub(now.duration_since(since));
        Some((left.as_secs_f32().ceil() as u64).max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOKING: Around = Around {
        page: true,
        window_active: true,
        next: true,
        question: false,
    };

    fn secs(s: f32) -> Duration {
        Duration::from_secs_f32(s)
    }

    /// Ended at the returned time, with the next file there.
    fn ended() -> (Countdown, Instant) {
        let (mut c, t) = (Countdown::default(), Instant::now());
        let run = c.finished(Stop::End, true, t).unwrap();
        c.found(run);
        (c, t)
    }

    #[test]
    fn counts_ten_seconds_after_the_end() {
        let (mut c, t) = ended();
        let run = c.follow(LOOKING, t).unwrap();
        // Asked again, it does not start again.
        assert_eq!(c.follow(LOOKING, t + secs(1.0)), None);
        assert!(c.runs(run));
        assert_eq!(c.seconds_left(t), Some(10));
        assert_eq!(c.seconds_left(t + secs(1.01)), Some(9));
        assert_eq!(c.seconds_left(t + secs(9.5)), Some(1));
        assert_eq!(c.seconds_left(t + secs(11.0)), Some(1));
        assert!((c.progress(t + secs(5.0)).unwrap() - 0.5).abs() < 1e-3);
        assert_eq!(c.progress(t + secs(11.0)), Some(1.0));
    }

    #[test]
    fn nothing_counts_before_an_end_or_without_the_next_file() {
        let t = Instant::now();
        let mut c = Countdown::default();
        assert_eq!(c.follow(LOOKING, t), None);
        assert!(!c.is_on());
        let first = c.finished(Stop::End, true, t).unwrap();
        assert_eq!(c.follow(LOOKING, t), None);
        assert_eq!(c.progress(t), None);
        // The answer about the episode before this one says nothing.
        c.finished(Stop::End, true, t);
        c.found(first);
        assert_eq!(c.follow(LOOKING, t), None);
    }

    #[test]
    fn whatever_stops_it_stops_it_for_good() {
        let away = [
            Around {
                page: false,
                ..LOOKING
            },
            Around {
                window_active: false,
                ..LOOKING
            },
            Around {
                next: false,
                ..LOOKING
            },
            Around {
                question: true,
                ..LOOKING
            },
        ];
        for around in away {
            let (mut c, t) = ended();
            let run = c.follow(LOOKING, t).unwrap();
            assert_eq!(c.follow(around, t + secs(2.0)), None, "{around:?}");
            assert!(!c.runs(run) && !c.is_on(), "{around:?}");
            assert_eq!(c.follow(LOOKING, t + secs(2.5)), None, "{around:?}");
            assert_eq!(c.seconds_left(t + secs(2.5)), None);
        }
        let (mut c, t) = ended();
        let run = c.follow(LOOKING, t).unwrap();
        c.stop();
        assert!(!c.runs(run));
        assert_eq!(c.follow(LOOKING, t), None);
    }

    /// At the end mpv's window is the active one: Seiton's gets a moment, not all evening.
    #[test]
    fn the_window_may_take_a_moment_to_become_active() {
        let behind = Around {
            window_active: false,
            ..LOOKING
        };
        let (mut c, t) = ended();
        assert_eq!(c.follow(behind, t), None);
        assert!(c.is_on());
        assert!(c.follow(LOOKING, t + secs(1.0)).is_some());
        // The ten seconds start when it is seen.
        assert_eq!(c.seconds_left(t + secs(1.0)), Some(10));

        let (mut c, t) = ended();
        assert_eq!(c.follow(behind, t), None);
        assert_eq!(c.follow(LOOKING, t + secs(4.0)), None);
        assert!(!c.is_on());
    }

    #[test]
    fn a_clock_of_an_earlier_countdown_starts_nothing() {
        let (mut c, t) = ended();
        let first = c.follow(LOOKING, t).unwrap();
        c.reset();
        let run = c.finished(Stop::End, true, t + secs(5.0)).unwrap();
        c.found(run);
        let second = c.follow(LOOKING, t + secs(5.0)).unwrap();
        assert!(!c.runs(first) && c.runs(second));
    }

    /// "90%, I close the player myself because I'm not watching the outro."
    #[test]
    fn closing_the_player_after_the_update_point_counts_like_the_end() {
        for how in [Stop::End, Stop::Quit] {
            let (mut c, t) = (Countdown::default(), Instant::now());
            let run = c.finished(how, true, t).unwrap();
            c.found(run);
            assert_eq!(c.follow(LOOKING, t), Some(run), "{how:?}");
        }
        // Before the point, or not closed by anyone: replaced, failed.
        for (how, watched) in [
            (Stop::Quit, false),
            (Stop::End, false),
            (Stop::Other, true),
            (Stop::Other, false),
        ] {
            let (mut c, t) = (Countdown::default(), Instant::now());
            assert_eq!(c.finished(how, watched, t), None, "{how:?}");
            assert!(!c.is_on(), "{how:?}");
        }
    }

    #[test]
    fn the_update_point_is_the_same_whatever_became_of_the_update() {
        let at = |percent: f64| Some((14.4 * percent, 1440.0));
        for phase in [
            Phase::Idle,
            Phase::Watching { percent: 90 },
            Phase::Cancelled,
            Phase::Denied(crate::DenyReason::OutsideLibrary),
            Phase::Confirming { due: true },
        ] {
            assert!(watched(phase, 85, at(90.0)), "{phase:?}");
            assert!(!watched(phase, 85, at(80.0)), "{phase:?}");
            assert!(!watched(phase, 85, None), "{phase:?}");
        }
        // "Update now" early on.
        assert!(watched(Phase::Committed, 85, at(20.0)));
    }

    /// `keep-open`: the player stands at the end until it is closed.
    #[test]
    fn closing_the_player_at_the_end_neither_stops_nor_repeats_it() {
        let (mut c, t) = ended();
        let run = c.follow(LOOKING, t).unwrap();
        assert_eq!(c.finished(Stop::Quit, true, t + secs(4.0)), None);
        assert!(c.runs(run));
        assert_eq!(c.seconds_left(t + secs(4.0)), Some(6));

        // Stopped by hand: closing the player is no change of mind.
        c.stop();
        assert_eq!(c.finished(Stop::Quit, true, t + secs(5.0)), None);
        assert_eq!(c.follow(LOOKING, t + secs(5.0)), None);
        // The next file is.
        c.reset();
        assert!(c.finished(Stop::Quit, true, t + secs(9.0)).is_some());

        // Nobody looked at the end: closing it later is the end.
        let behind = Around {
            window_active: false,
            ..LOOKING
        };
        let (mut c, t) = ended();
        c.follow(behind, t + secs(4.0));
        assert!(!c.is_on());
        let run = c.finished(Stop::Quit, true, t + secs(60.0)).unwrap();
        c.found(run);
        assert!(c.follow(LOOKING, t + secs(60.0)).is_some());
    }
}
