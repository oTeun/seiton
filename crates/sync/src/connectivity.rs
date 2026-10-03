//! Connectivity state (DATA-09): fed by request outcomes, with an exponential probe backoff
//! while offline (15 s doubling to 5 min). Pure: time is passed in.

/// Minimum and maximum delay between probes while offline, seconds.
pub const PROBE_MIN_SECS: i64 = 15;
pub const PROBE_MAX_SECS: i64 = 300;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Connectivity {
    /// Requests succeed (or nothing has failed yet).
    #[default]
    Online,
    /// AniList answers but misbehaves (5xx, DDoS protection page): back off, keep caches.
    Degraded,
    /// Cannot reach AniList. A normal state: every page renders from the store.
    Offline,
}

/// Tracks connectivity and when to probe next.
#[derive(Clone, Debug, Default)]
pub struct ConnectivityTracker {
    state: Connectivity,
    backoff: i64,
    next_probe_at: i64,
}

impl ConnectivityTracker {
    pub fn state(&self) -> Connectivity {
        self.state
    }

    pub fn is_online(&self) -> bool {
        self.state != Connectivity::Offline
    }

    /// A request succeeded. Returns true when this is a recovery (was not online).
    pub fn on_success(&mut self) -> bool {
        let recovered = self.state != Connectivity::Online;
        self.state = Connectivity::Online;
        self.backoff = 0;
        self.next_probe_at = 0;
        recovered
    }

    /// Connection failure: go offline and schedule the next probe with backoff.
    pub fn on_offline(&mut self, now: i64) {
        self.backoff = if self.state == Connectivity::Offline {
            (self.backoff * 2).clamp(PROBE_MIN_SECS, PROBE_MAX_SECS)
        } else {
            PROBE_MIN_SECS
        };
        self.state = Connectivity::Offline;
        self.next_probe_at = now + self.backoff;
    }

    /// Server trouble while reachable.
    pub fn on_degraded(&mut self) {
        if self.state == Connectivity::Online {
            self.state = Connectivity::Degraded;
        }
    }

    /// When the next probe is due (only meaningful while offline).
    pub fn next_probe_at(&self) -> Option<i64> {
        (self.state == Connectivity::Offline).then_some(self.next_probe_at)
    }

    /// Force an immediate probe (e.g. the OS reports a network change, or the user clicks
    /// "Synchronize").
    pub fn probe_now(&mut self, now: i64) {
        if self.state == Connectivity::Offline {
            self.next_probe_at = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_and_caps() {
        let mut c = ConnectivityTracker::default();
        assert!(c.is_online());
        c.on_offline(1000);
        assert_eq!(c.next_probe_at(), Some(1015));
        let mut expected = [30, 60, 120, 240, 300, 300].into_iter();
        for _ in 0..6 {
            c.on_offline(1000);
            assert_eq!(c.next_probe_at(), Some(1000 + expected.next().unwrap()));
        }
        assert!(c.on_success());
        assert_eq!(c.next_probe_at(), None);
        assert!(!c.on_success());
        c.on_offline(5000);
        assert_eq!(c.next_probe_at(), Some(5015));
    }

    #[test]
    fn degraded_only_from_online() {
        let mut c = ConnectivityTracker::default();
        c.on_degraded();
        assert_eq!(c.state(), Connectivity::Degraded);
        assert!(c.is_online());
        c.on_offline(0);
        c.on_degraded();
        assert_eq!(c.state(), Connectivity::Offline);
        c.probe_now(3);
        assert_eq!(c.next_probe_at(), Some(3));
    }
}
