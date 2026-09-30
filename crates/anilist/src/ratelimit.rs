//! Client-side token-bucket rate limiter (SYNC-08).
//!
//! AniList's nominal limit is 90 requests/minute but is currently degraded to 30/minute, so the
//! rate is configurable (default 30). The bucket logic ([`Bucket`]) is pure and driven by a
//! [`Clock`], so it is tested with a fake clock; [`RateLimiter`] wraps it for async use.

use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Monotonic time source: elapsed time since an arbitrary origin.
pub trait Clock: Send + Sync {
    fn now(&self) -> Duration;
}

/// Real clock (tokio's `Instant`, so `tokio::time::pause` works in tests).
pub struct SystemClock {
    origin: tokio::time::Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            origin: tokio::time::Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.origin.elapsed()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RateLimitConfig {
    /// Sustained requests per minute.
    pub per_minute: u32,
    /// Bucket capacity (max burst).
    pub burst: u32,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            per_minute: 30,
            burst: 5,
        }
    }
}

/// Pure token bucket. Times are `Duration`s from the clock origin.
#[derive(Debug)]
pub struct Bucket {
    capacity: f64,
    /// Tokens per second.
    rate: f64,
    tokens: f64,
    last: Duration,
    /// No token is granted before this instant (429 / exhausted-quota backoff).
    blocked_until: Duration,
}

impl Bucket {
    pub fn new(cfg: RateLimitConfig, now: Duration) -> Self {
        let capacity = f64::from(cfg.burst.max(1));
        Self {
            capacity,
            rate: f64::from(cfg.per_minute.max(1)) / 60.0,
            tokens: capacity,
            last: now,
            blocked_until: Duration::ZERO,
        }
    }

    fn refill(&mut self, now: Duration) {
        if now > self.last {
            let dt = (now - self.last).as_secs_f64();
            self.tokens = (self.tokens + dt * self.rate).min(self.capacity);
            self.last = now;
        }
    }

    /// Take a token if one is available now; otherwise return how long to wait.
    pub fn try_acquire(&mut self, now: Duration) -> Result<(), Duration> {
        if now < self.blocked_until {
            return Err(self.blocked_until - now);
        }
        self.refill(now);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            Ok(())
        } else {
            let secs = (1.0 - self.tokens) / self.rate;
            Err(Duration::from_secs_f64(secs).max(Duration::from_millis(1)))
        }
    }

    /// Hold every request until `now + wait` (429 with Retry-After) and drain the bucket so the
    /// burst does not immediately resume afterwards.
    pub fn penalize(&mut self, now: Duration, wait: Duration) {
        self.blocked_until = self.blocked_until.max(now + wait);
        // Refill restarts from the end of the block with an empty bucket.
        self.last = self.blocked_until;
        self.tokens = 0.0;
    }

    /// Instant until which requests are blocked (zero when never blocked).
    pub fn blocked_until(&self) -> Duration {
        self.blocked_until
    }
}

/// Async, shareable limiter.
#[derive(Clone)]
pub struct RateLimiter {
    inner: Arc<Mutex<Bucket>>,
    clock: Arc<dyn Clock>,
}

impl RateLimiter {
    pub fn new(cfg: RateLimitConfig) -> Self {
        Self::with_clock(cfg, Arc::new(SystemClock::new()))
    }

    pub fn with_clock(cfg: RateLimitConfig, clock: Arc<dyn Clock>) -> Self {
        let bucket = Bucket::new(cfg, clock.now());
        Self {
            inner: Arc::new(Mutex::new(bucket)),
            clock,
        }
    }

    /// Wait until a request may be sent.
    pub async fn acquire(&self) {
        loop {
            let wait = {
                let mut b = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                match b.try_acquire(self.clock.now()) {
                    Ok(()) => return,
                    Err(w) => w,
                }
            };
            tokio::time::sleep(wait).await;
        }
    }

    /// Back off after a 429 or an exhausted `X-RateLimit-Remaining`.
    pub fn penalize(&self, wait: Duration) {
        let mut b = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        b.penalize(self.clock.now(), wait);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct FakeClock(AtomicU64);
    impl FakeClock {
        fn advance(&self, d: Duration) {
            self.0.fetch_add(d.as_millis() as u64, Ordering::SeqCst);
        }
    }
    impl Clock for FakeClock {
        fn now(&self) -> Duration {
            Duration::from_millis(self.0.load(Ordering::SeqCst))
        }
    }

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    #[test]
    fn burst_then_refill_at_configured_rate() {
        // 30/min = one token per 2 s; burst 3.
        let cfg = RateLimitConfig {
            per_minute: 30,
            burst: 3,
        };
        let mut b = Bucket::new(cfg, Duration::ZERO);
        for _ in 0..3 {
            assert!(b.try_acquire(Duration::ZERO).is_ok());
        }
        let wait = b.try_acquire(Duration::ZERO).unwrap_err();
        assert_eq!(wait, secs(2));
        // Half way: one second left.
        assert_eq!(b.try_acquire(secs(1)).unwrap_err(), secs(1));
        assert!(b.try_acquire(secs(2)).is_ok());
        // Sustained: 10 more requests need 20 s.
        let mut t = secs(2);
        for _ in 0..10 {
            while let Err(w) = b.try_acquire(t) {
                t += w;
            }
        }
        assert_eq!(t, secs(22));
    }

    #[test]
    fn refill_is_capped_at_capacity() {
        let cfg = RateLimitConfig {
            per_minute: 60,
            burst: 2,
        };
        let mut b = Bucket::new(cfg, Duration::ZERO);
        assert!(b.try_acquire(secs(3600)).is_ok());
        assert!(b.try_acquire(secs(3600)).is_ok());
        assert!(b.try_acquire(secs(3600)).is_err());
    }

    #[test]
    fn penalize_blocks_and_drains() {
        let cfg = RateLimitConfig {
            per_minute: 60,
            burst: 5,
        };
        let mut b = Bucket::new(cfg, Duration::ZERO);
        b.penalize(secs(10), secs(30));
        assert_eq!(b.blocked_until(), secs(40));
        assert_eq!(b.try_acquire(secs(15)).unwrap_err(), secs(25));
        // Just after the block: bucket was drained, so refill from empty (1 token/s).
        assert_eq!(b.try_acquire(secs(40)).unwrap_err(), secs(1));
        assert!(b.try_acquire(secs(41)).is_ok());
        // A shorter penalty never shortens an existing one.
        b.penalize(secs(41), secs(1));
        assert_eq!(b.blocked_until(), secs(42));
        b.penalize(secs(41), secs(100));
        b.penalize(secs(41), secs(5));
        assert_eq!(b.blocked_until(), secs(141));
    }

    #[test]
    fn default_is_thirty_per_minute() {
        assert_eq!(RateLimitConfig::default().per_minute, 30);
    }

    #[tokio::test(start_paused = true)]
    async fn async_acquire_waits_with_paused_time() {
        let rl = RateLimiter::new(RateLimitConfig {
            per_minute: 60,
            burst: 1,
        });
        let start = tokio::time::Instant::now();
        rl.acquire().await;
        rl.acquire().await;
        rl.acquire().await;
        assert!(start.elapsed() >= secs(2));
        rl.penalize(secs(30));
        let t = tokio::time::Instant::now();
        rl.acquire().await;
        assert!(t.elapsed() >= secs(30));
    }

    #[test]
    fn limiter_uses_injected_clock() {
        let clock = Arc::new(FakeClock(AtomicU64::new(0)));
        let rl = RateLimiter::with_clock(
            RateLimitConfig {
                per_minute: 60,
                burst: 1,
            },
            clock.clone(),
        );
        {
            let mut b = rl.inner.lock().unwrap();
            assert!(b.try_acquire(clock.now()).is_ok());
            assert!(b.try_acquire(clock.now()).is_err());
        }
        clock.advance(secs(1));
        let mut b = rl.inner.lock().unwrap();
        assert!(b.try_acquire(clock.now()).is_ok());
    }
}
