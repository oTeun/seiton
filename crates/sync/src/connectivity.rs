//! Connectivity state (DATA-09): fed by request outcomes, with an exponential probe backoff
//! while offline (15 s doubling to 5 min). The OS network-change hint only schedules a probe at
//! once; the probe's answer decides the state. Pure: time is passed in.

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

/// What the OS reports about the network (DATA-09, from `seiton_platform::network`). Only a
/// hint: Windows can report "local access" behind a proxy that does reach AniList, and a fresh
/// link can come up before DNS works, so a hint never sets the state by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkHint {
    /// The OS has internet access again.
    Up,
    /// The OS lost internet access.
    Down,
}

/// Tracks connectivity and when to probe next.
#[derive(Clone, Debug, Default)]
pub struct ConnectivityTracker {
    state: Connectivity,
    backoff: i64,
    /// When the next probe is due: the backoff while offline, or a check after an OS hint.
    probe_at: Option<i64>,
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
        self.probe_at = None;
        recovered
    }

    /// A probe got an answer. Recovers from offline; while online (a check after an OS hint)
    /// it only clears the pending check, so a degraded server stays degraded. Returns true on
    /// recovery.
    pub fn on_probe_ok(&mut self) -> bool {
        if self.state == Connectivity::Offline {
            return self.on_success();
        }
        self.probe_at = None;
        false
    }

    /// Connection failure: go offline and schedule the next probe with backoff.
    pub fn on_offline(&mut self, now: i64) {
        self.backoff = if self.state == Connectivity::Offline {
            (self.backoff * 2).clamp(PROBE_MIN_SECS, PROBE_MAX_SECS)
        } else {
            PROBE_MIN_SECS
        };
        self.state = Connectivity::Offline;
        self.probe_at = Some(now + self.backoff);
    }

    /// Server trouble while reachable.
    pub fn on_degraded(&mut self) {
        if self.state == Connectivity::Online {
            self.state = Connectivity::Degraded;
        }
    }

    /// When the next probe is due: the backoff while offline, or right after an OS hint.
    pub fn next_probe_at(&self) -> Option<i64> {
        self.probe_at
    }

    /// Force an immediate probe while offline (the user clicks "Synchronize" or retries).
    pub fn probe_now(&mut self, now: i64) {
        if self.state == Connectivity::Offline {
            self.probe_at = Some(now);
        }
    }

    /// DATA-09: the OS reports a network change. Returns true when a probe is now due, so the
    /// engine should wake up.
    ///
    /// * `Up` while offline: probe at once instead of waiting out the backoff (up to 5 min),
    ///   and restart the backoff so a probe that races DHCP/DNS retries after 15 s.
    /// * `Down` while online or degraded: check at once instead of waiting for the next
    ///   request to fail. A probe that still gets through keeps the state.
    /// * A hint that agrees with the current state changes nothing.
    pub fn on_network_hint(&mut self, hint: NetworkHint, now: i64) -> bool {
        match (hint, self.state) {
            (NetworkHint::Up, Connectivity::Offline) => {
                self.backoff = 0;
                self.probe_at = Some(now);
                true
            }
            (NetworkHint::Down, Connectivity::Online | Connectivity::Degraded) => {
                self.probe_at = Some(now);
                true
            }
            _ => false,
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

    #[test]
    fn probe_now_only_while_offline() {
        let mut c = ConnectivityTracker::default();
        c.probe_now(5);
        assert_eq!(c.next_probe_at(), None);
    }

    #[test]
    fn hint_up_probes_at_once_and_restarts_the_backoff() {
        let mut c = ConnectivityTracker::default();
        for _ in 0..6 {
            c.on_offline(1000);
        }
        assert_eq!(c.next_probe_at(), Some(1300));
        assert!(c.on_network_hint(NetworkHint::Up, 1010));
        assert_eq!(c.next_probe_at(), Some(1010));
        // Still offline: only the probe decides.
        assert_eq!(c.state(), Connectivity::Offline);
        // The link came up before DNS: the failed probe retries after the minimum, not 5 min.
        c.on_offline(1010);
        assert_eq!(c.next_probe_at(), Some(1010 + PROBE_MIN_SECS));
        assert!(c.on_probe_ok());
        assert_eq!(c.state(), Connectivity::Online);
        assert_eq!(c.next_probe_at(), None);
    }

    #[test]
    fn hint_down_checks_without_changing_the_state() {
        let mut c = ConnectivityTracker::default();
        assert!(c.on_network_hint(NetworkHint::Down, 50));
        assert_eq!(c.state(), Connectivity::Online);
        assert_eq!(c.next_probe_at(), Some(50));
        // The probe still gets through (e.g. Windows reports "local access" behind a proxy).
        assert!(!c.on_probe_ok());
        assert_eq!(c.state(), Connectivity::Online);
        assert_eq!(c.next_probe_at(), None);
        // The probe fails: offline, with the normal backoff from here.
        assert!(c.on_network_hint(NetworkHint::Down, 60));
        c.on_offline(60);
        assert_eq!(c.state(), Connectivity::Offline);
        assert_eq!(c.next_probe_at(), Some(60 + PROBE_MIN_SECS));
    }

    #[test]
    fn hint_down_keeps_a_degraded_server_degraded() {
        let mut c = ConnectivityTracker::default();
        c.on_degraded();
        assert!(c.on_network_hint(NetworkHint::Down, 7));
        assert!(!c.on_probe_ok());
        assert_eq!(c.state(), Connectivity::Degraded);
    }

    #[test]
    fn hints_that_agree_with_the_state_do_nothing() {
        let mut c = ConnectivityTracker::default();
        assert!(!c.on_network_hint(NetworkHint::Up, 1));
        assert_eq!(c.next_probe_at(), None);
        c.on_offline(100);
        assert!(!c.on_network_hint(NetworkHint::Down, 101));
        assert_eq!(c.next_probe_at(), Some(115));
    }
}
