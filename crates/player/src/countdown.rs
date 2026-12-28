//! The countdown to the next episode on the Now Playing page (NP-01). Pure: the owner tells it
//! what goes on around it and runs the clock.
//!
//! It runs once per episode that played to its end, while its owner looks at the page. Anything
//! else ends it for good: rather no countdown than an episode nobody asked for.

use std::time::{Duration, Instant};

/// How long the next episode takes to start.
pub const LENGTH: Duration = Duration::from_secs(10);
/// How long Seiton's window may take to become the active one: at the end of an episode that is
/// still mpv's.
const FOCUS_GRACE: Duration = Duration::from_secs(3);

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
    /// The episode ended; `found`: the next one's file is there.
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
    /// Tells a check or clock of an earlier countdown apart.
    run: u64,
}

impl Countdown {
    /// The episode played to its end. It counts once [`Self::found`] is called with the run this
    /// returns.
    pub fn ended(&mut self, now: Instant) -> u64 {
        self.run += 1;
        self.state = State::Ended {
            at: now,
            found: false,
        };
        self.run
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
            State::Ended { at, .. } if now.duration_since(at) > FOCUS_GRACE => self.stop(),
            State::Ended { found: true, .. } if around.window_active => {
                self.state = State::Running { since: now };
                return Some(self.run);
            }
            State::Running { .. } if !around.window_active => self.stop(),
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
        let run = c.ended(t);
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
        let first = c.ended(t);
        assert_eq!(c.follow(LOOKING, t), None);
        assert_eq!(c.progress(t), None);
        // The answer about the episode before this one says nothing.
        c.ended(t);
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
        let run = c.ended(t + secs(5.0));
        c.found(run);
        let second = c.follow(LOOKING, t + secs(5.0)).unwrap();
        assert!(!c.runs(first) && c.runs(second));
    }
}
