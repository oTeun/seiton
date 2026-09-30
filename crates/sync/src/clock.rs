//! Wall-clock source. Store and queue timestamps are unix seconds; the engine asks the clock
//! instead of `SystemTime` so tests can drive time with tokio's paused clock.

use std::time::{SystemTime, UNIX_EPOCH};

pub trait Clock: Send + Sync + 'static {
    /// Current time, unix seconds.
    fn now(&self) -> i64;
}

/// The real clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64)
    }
}

/// Unix time derived from tokio's clock: `base + elapsed`. Under `tokio::time::pause()` it
/// advances exactly with `tokio::time::advance` and auto-advance, so sleeps and timestamps stay
/// consistent in tests.
#[derive(Clone, Copy, Debug)]
pub struct TokioClock {
    base: i64,
    start: tokio::time::Instant,
}

impl TokioClock {
    pub fn new(base_unix: i64) -> Self {
        TokioClock {
            base: base_unix,
            start: tokio::time::Instant::now(),
        }
    }
}

impl Clock for TokioClock {
    fn now(&self) -> i64 {
        self.base + self.start.elapsed().as_secs() as i64
    }
}
