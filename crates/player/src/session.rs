//! Now-playing update session (NP-02..09): whether and when the playing episode is written to
//! the list. Pure: driven by player events and elapsed seconds, no timers or IO.
//!
//! Port of Taiga v2 `track/update_decision.cpp` + `update_session.cpp`, with Seiton's additions:
//! the percent-watched trigger (NP-09, strict `>`; the first position after a file change never
//! fires, like Seanime), pausing the countdown while mpv is paused (NP-08), the episode-ahead
//! policy (SET-REC-02) and the "ask before updating" confirmation (SET-REC-03).

use seiton_core::{AnimeId, ListEntry, ListStatus};

/// Why an update is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DenyReason {
    /// The file is outside the library folders and "library only" is on.
    OutsideLibrary,
    /// No usable episode number, or past the episode count.
    InvalidEpisode,
    /// The list already has this episode (or the anime is completed).
    AlreadyWatched,
    /// Skips ahead and the policy is "ignore".
    SkipsAhead,
}

/// Why an update waits for the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmReason {
    /// The episode is ahead of the next one (e.g. watching 5 after 2).
    SkipsAhead,
    /// "Ask before updating" is on.
    Asked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Confirm(ConfirmReason),
    Deny(DenyReason),
}

/// SET-REC-02 policy for an episode ahead of the next one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AheadPolicy {
    Allow,
    #[default]
    Confirm,
    Ignore,
}

/// The episode being played, as recognized.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayingEpisode {
    pub anime_id: AnimeId,
    /// Episode numbers in the file (usually one; a range for batch files).
    pub numbers: Vec<u32>,
    /// Anime episode count, if known.
    pub total: Option<u32>,
    /// Outside every library folder (and library folders are configured).
    pub outside_library: bool,
}

impl PlayingEpisode {
    /// Taiga: the highest number of the range, else 1 for single-episode anime.
    pub fn watched_number(&self) -> Option<u32> {
        match self.numbers.iter().max() {
            Some(&n) if n > 0 => Some(n),
            _ if self.total == Some(1) => Some(1),
            _ => None,
        }
    }
}

/// NP-03, MATCH-13: Taiga `decideUpdate` plus the ahead policy and confirmation option.
pub fn decide(
    ep: &PlayingEpisode,
    entry: Option<&ListEntry>,
    library_only: bool,
    ahead: AheadPolicy,
    ask_confirmation: bool,
) -> Decision {
    if library_only && ep.outside_library {
        return Decision::Deny(DenyReason::OutsideLibrary);
    }
    let Some(number) = ep.watched_number() else {
        return Decision::Deny(DenyReason::InvalidEpisode);
    };
    if ep.total.is_some_and(|t| number > t) {
        return Decision::Deny(DenyReason::InvalidEpisode);
    }
    let entry = entry.filter(|e| !e.pending_delete);
    let watched = entry.map_or(0, |e| e.progress);
    let rewatching = entry.is_some_and(|e| e.status == ListStatus::Repeating);
    let completed = entry.is_some_and(|e| e.status == ListStatus::Completed);
    if !rewatching && (completed || number < watched || (number == watched && ep.total != Some(1)))
    {
        return Decision::Deny(DenyReason::AlreadyWatched);
    }
    let lowest = ep
        .numbers
        .iter()
        .copied()
        .filter(|&n| n > 0)
        .min()
        .unwrap_or(number);
    if lowest > watched + 1 {
        return match ahead {
            AheadPolicy::Allow => Decision::Allow,
            AheadPolicy::Confirm => Decision::Confirm(ConfirmReason::SkipsAhead),
            AheadPolicy::Ignore => Decision::Deny(DenyReason::SkipsAhead),
        };
    }
    if ask_confirmation {
        Decision::Confirm(ConfirmReason::Asked)
    } else {
        Decision::Allow
    }
}

/// Session settings (SET-REC-03): the NP-04 triggers (delay, player close, percent).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionConfig {
    /// Countdown before updating; `None` = no countdown (only the percent triggers),
    /// `Some(0)` = immediately.
    pub delay_secs: Option<u32>,
    /// Update only when the player closes (after the delay or percent trigger).
    pub wait_for_close: bool,
    /// Percent of the episode that triggers the update (1-100).
    pub percent: u8,
    /// Stop counting while mpv is paused.
    pub pause_while_paused: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        SessionConfig {
            delay_secs: None,
            wait_for_close: false,
            percent: 85,
            pause_while_paused: true,
        }
    }
}

/// Visible state of the session (drives the now-playing bar).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Denied(DenyReason),
    /// Seconds left before the update, and whether counting is paused.
    Countdown {
        remaining: u32,
        paused: bool,
    },
    /// No countdown: the update waits until this percent of the episode was watched.
    Watching {
        percent: u8,
    },
    WaitingForClose,
    Confirming(ConfirmReason),
    Committed,
    Cancelled,
}

/// What the owner must do after feeding an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// Write episode `number` of `anime_id` to the list now.
    Commit { anime_id: AnimeId, number: u32 },
    /// A confirmation became due: notify if the window is inactive (NP-07).
    ConfirmationRequested,
}

/// The update session for the media currently playing.
#[derive(Clone, Debug)]
pub struct NowPlayingSession {
    config: SessionConfig,
    episode: Option<PlayingEpisode>,
    decision: Option<Decision>,
    elapsed: u32,
    player_paused: bool,
    percent_reached: bool,
    /// A position was seen for this file (the first one never triggers).
    seen_position: bool,
    dismissed: bool,
    committed: bool,
    notified: bool,
}

impl NowPlayingSession {
    pub fn new(config: SessionConfig) -> Self {
        NowPlayingSession {
            config,
            episode: None,
            decision: None,
            elapsed: 0,
            player_paused: false,
            percent_reached: false,
            seen_position: false,
            dismissed: false,
            committed: false,
            notified: false,
        }
    }

    pub fn config(&self) -> &SessionConfig {
        &self.config
    }

    /// New settings apply to the next media (Taiga snapshots them per session).
    pub fn set_config(&mut self, config: SessionConfig) {
        self.config = config;
    }

    pub fn episode(&self) -> Option<&PlayingEpisode> {
        self.episode.as_ref()
    }

    pub fn decision(&self) -> Option<Decision> {
        self.decision
    }

    /// A new (recognized) media started. Resets the session unless it is the same episode.
    pub fn start(&mut self, episode: PlayingEpisode, decision: Decision) -> Vec<Output> {
        if self.episode.as_ref() == Some(&episode) {
            self.decision = Some(decision);
            return self.evaluate();
        }
        *self = NowPlayingSession::new(self.config.clone());
        self.episode = Some(episode);
        self.decision = Some(decision);
        self.evaluate()
    }

    /// Unrecognized media or nothing playing.
    pub fn clear(&mut self) {
        *self = NowPlayingSession::new(self.config.clone());
    }

    /// One second of playback time passed (skipped while paused when configured).
    pub fn tick(&mut self) -> Vec<Output> {
        if self.episode.is_none() || (self.config.pause_while_paused && self.player_paused) {
            return Vec::new();
        }
        self.elapsed = self.elapsed.saturating_add(1);
        self.evaluate()
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.player_paused = paused;
    }

    /// mpv `time-pos` / `duration`.
    pub fn position(&mut self, time_pos: f64, duration: f64) -> Vec<Output> {
        if self.episode.is_none() || duration <= 0.0 || !time_pos.is_finite() {
            return Vec::new();
        }
        let first = !self.seen_position;
        self.seen_position = true;
        if !first && !self.percent_reached {
            let ratio = time_pos / duration;
            if ratio > f64::from(self.config.percent.clamp(1, 100)) / 100.0 {
                self.percent_reached = true;
                return self.evaluate();
            }
        }
        Vec::new()
    }

    /// The player closed (or stopped playing this file).
    pub fn media_closed(&mut self) -> Vec<Output> {
        let out = match self.phase() {
            Phase::WaitingForClose => self.commit(),
            // A due confirmation stays on screen after the player closes.
            Phase::Confirming(_) if self.triggered() => return Vec::new(),
            _ => Vec::new(),
        };
        let keep = matches!(self.phase(), Phase::Committed);
        if !keep {
            self.clear();
        }
        out
    }

    /// "Update now" / "Update to N": commit unless denied.
    pub fn accept(&mut self) -> Vec<Output> {
        match self.decision {
            Some(Decision::Deny(_)) | None => Vec::new(),
            _ if self.committed => Vec::new(),
            _ => self.commit(),
        }
    }

    /// "Cancel" / "Ignore".
    pub fn cancel(&mut self) {
        if self.episode.is_some() && !self.committed {
            self.dismissed = true;
        }
    }

    fn triggered(&self) -> bool {
        self.config.delay_secs.is_some_and(|d| self.elapsed >= d) || self.percent_reached
    }

    fn commit(&mut self) -> Vec<Output> {
        let Some(ep) = &self.episode else {
            return Vec::new();
        };
        let Some(number) = ep.watched_number() else {
            return Vec::new();
        };
        self.committed = true;
        vec![Output::Commit {
            anime_id: ep.anime_id,
            number,
        }]
    }

    fn evaluate(&mut self) -> Vec<Output> {
        match (self.decision, self.committed, self.dismissed) {
            (Some(Decision::Allow), false, false)
                if self.triggered() && !self.config.wait_for_close =>
            {
                self.commit()
            }
            (Some(Decision::Confirm(_)), false, false) if self.triggered() && !self.notified => {
                self.notified = true;
                vec![Output::ConfirmationRequested]
            }
            _ => Vec::new(),
        }
    }

    /// Current phase for display.
    pub fn phase(&self) -> Phase {
        let Some(decision) = self.decision else {
            return Phase::Idle;
        };
        if self.committed {
            return Phase::Committed;
        }
        match decision {
            Decision::Deny(r) => Phase::Denied(r),
            _ if self.dismissed => Phase::Cancelled,
            Decision::Allow if self.triggered() => Phase::WaitingForClose,
            Decision::Allow => match self.config.delay_secs {
                Some(delay) => Phase::Countdown {
                    remaining: delay.saturating_sub(self.elapsed),
                    paused: self.config.pause_while_paused && self.player_paused,
                },
                None => Phase::Watching {
                    percent: self.config.percent.clamp(1, 100),
                },
            },
            Decision::Confirm(r) => Phase::Confirming(r),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ep(numbers: &[u32], total: Option<u32>) -> PlayingEpisode {
        PlayingEpisode {
            anime_id: AnimeId(1),
            numbers: numbers.to_vec(),
            total,
            outside_library: false,
        }
    }

    fn entry(progress: u32, status: ListStatus) -> ListEntry {
        let mut e = ListEntry::new(AnimeId(1));
        e.progress = progress;
        e.status = status;
        e
    }

    fn dec(e: &PlayingEpisode, entry_: Option<&ListEntry>) -> Decision {
        decide(e, entry_, false, AheadPolicy::Confirm, false)
    }

    #[test]
    fn decisions() {
        let watching = entry(4, ListStatus::Current);
        assert_eq!(dec(&ep(&[5], Some(12)), Some(&watching)), Decision::Allow);
        assert_eq!(
            dec(&ep(&[5], None), None),
            Decision::Confirm(ConfirmReason::SkipsAhead)
        );
        assert_eq!(dec(&ep(&[1], None), None), Decision::Allow);
        assert_eq!(
            dec(&ep(&[4], Some(12)), Some(&watching)),
            Decision::Deny(DenyReason::AlreadyWatched)
        );
        assert_eq!(
            dec(&ep(&[3], Some(12)), Some(&watching)),
            Decision::Deny(DenyReason::AlreadyWatched)
        );
        assert_eq!(
            dec(&ep(&[13], Some(12)), Some(&watching)),
            Decision::Deny(DenyReason::InvalidEpisode)
        );
        assert_eq!(
            dec(&ep(&[], Some(12)), None),
            Decision::Deny(DenyReason::InvalidEpisode)
        );
        // A movie without a number is episode 1.
        assert_eq!(dec(&ep(&[], Some(1)), None), Decision::Allow);
        // Watching a movie again (1 of 1) is allowed only when not completed.
        let movie = entry(1, ListStatus::Current);
        assert_eq!(dec(&ep(&[1], Some(1)), Some(&movie)), Decision::Allow);
        let done = entry(12, ListStatus::Completed);
        assert_eq!(
            dec(&ep(&[1], Some(12)), Some(&done)),
            Decision::Deny(DenyReason::AlreadyWatched)
        );
        // Rewatching starts over.
        let rewatch = entry(0, ListStatus::Repeating);
        assert_eq!(dec(&ep(&[1], Some(12)), Some(&rewatch)), Decision::Allow);
        // Ranges: 5-6 after 4 is fine, 7-8 after 4 skips ahead.
        assert_eq!(
            dec(&ep(&[5, 6], Some(12)), Some(&watching)),
            Decision::Allow
        );
        assert_eq!(
            dec(&ep(&[7, 8], Some(12)), Some(&watching)),
            Decision::Confirm(ConfirmReason::SkipsAhead)
        );
    }

    #[test]
    fn policies() {
        let e = ep(&[9], Some(12));
        assert_eq!(
            decide(&e, None, false, AheadPolicy::Allow, false),
            Decision::Allow
        );
        assert_eq!(
            decide(&e, None, false, AheadPolicy::Ignore, false),
            Decision::Deny(DenyReason::SkipsAhead)
        );
        let mut outside = ep(&[1], Some(12));
        outside.outside_library = true;
        assert_eq!(
            decide(&outside, None, true, AheadPolicy::Confirm, false),
            Decision::Deny(DenyReason::OutsideLibrary)
        );
        assert_eq!(
            decide(&ep(&[1], Some(12)), None, false, AheadPolicy::Confirm, true),
            Decision::Confirm(ConfirmReason::Asked)
        );
    }

    fn session(delay: u32) -> NowPlayingSession {
        NowPlayingSession::new(SessionConfig {
            delay_secs: Some(delay),
            ..Default::default()
        })
    }

    fn commit(n: u32) -> Vec<Output> {
        vec![Output::Commit {
            anime_id: AnimeId(1),
            number: n,
        }]
    }

    #[test]
    fn countdown_commits_after_delay() {
        let mut s = session(3);
        assert!(s.start(ep(&[2], Some(12)), Decision::Allow).is_empty());
        assert_eq!(
            s.phase(),
            Phase::Countdown {
                remaining: 3,
                paused: false
            }
        );
        assert!(s.tick().is_empty());
        assert!(s.tick().is_empty());
        assert_eq!(s.tick(), commit(2));
        assert_eq!(s.phase(), Phase::Committed);
        assert!(s.tick().is_empty(), "commits once");
    }

    #[test]
    fn zero_delay_commits_immediately() {
        let mut s = session(0);
        assert_eq!(s.start(ep(&[2], Some(12)), Decision::Allow), commit(2));
    }

    #[test]
    fn pause_stops_the_countdown() {
        let mut s = session(2);
        s.start(ep(&[2], Some(12)), Decision::Allow);
        s.set_paused(true);
        for _ in 0..10 {
            assert!(s.tick().is_empty());
        }
        assert_eq!(
            s.phase(),
            Phase::Countdown {
                remaining: 2,
                paused: true
            }
        );
        s.set_paused(false);
        s.tick();
        assert_eq!(s.tick(), commit(2));

        // Without the option, time keeps counting while paused.
        let mut s = NowPlayingSession::new(SessionConfig {
            delay_secs: Some(1),
            pause_while_paused: false,
            ..Default::default()
        });
        s.start(ep(&[2], Some(12)), Decision::Allow);
        s.set_paused(true);
        assert_eq!(s.tick(), commit(2));
    }

    #[test]
    fn percent_trigger_is_strict_and_skips_the_first_position() {
        let mut s = NowPlayingSession::new(SessionConfig {
            delay_secs: Some(600),
            percent: 80,
            ..Default::default()
        });
        s.start(ep(&[2], Some(12)), Decision::Allow);
        // Resuming a file at 90 %: the first position never fires.
        assert!(s.position(1300.0, 1440.0).is_empty());
        // Exactly 80 % does not fire (strict >).
        assert!(s.position(1152.0, 1440.0).is_empty());
        assert_eq!(s.position(1160.0, 1440.0), commit(2));
    }

    #[test]
    fn default_waits_for_85_percent_without_a_countdown() {
        // #36: a 24 min episode must not update after two minutes of playback.
        let mut s = NowPlayingSession::new(SessionConfig::default());
        assert!(s.start(ep(&[2], Some(12)), Decision::Allow).is_empty());
        assert_eq!(s.phase(), Phase::Watching { percent: 85 });
        for _ in 0..3600 {
            assert!(s.tick().is_empty());
        }
        assert!(s.position(10.0, 1440.0).is_empty());
        // 80 % is not enough any more; past 85 % updates.
        assert!(s.position(1160.0, 1440.0).is_empty());
        assert_eq!(s.position(1230.0, 1440.0), commit(2));
    }

    #[test]
    fn wait_for_close() {
        let mut s = NowPlayingSession::new(SessionConfig {
            delay_secs: Some(1),
            wait_for_close: true,
            ..Default::default()
        });
        s.start(ep(&[2], Some(12)), Decision::Allow);
        assert!(s.tick().is_empty());
        assert_eq!(s.phase(), Phase::WaitingForClose);
        assert_eq!(s.media_closed(), commit(2));
        // Closing before the trigger resets without updating.
        s.start(ep(&[3], Some(12)), Decision::Allow);
        assert!(s.media_closed().is_empty());
        assert_eq!(s.phase(), Phase::Idle);
    }

    #[test]
    fn confirmations() {
        let mut s = session(1);
        s.start(
            ep(&[5], Some(12)),
            Decision::Confirm(ConfirmReason::SkipsAhead),
        );
        assert_eq!(s.phase(), Phase::Confirming(ConfirmReason::SkipsAhead));
        assert_eq!(s.tick(), vec![Output::ConfirmationRequested]);
        assert!(s.tick().is_empty(), "asks once");
        // Still asking after the player closes.
        assert!(s.media_closed().is_empty());
        assert_eq!(s.phase(), Phase::Confirming(ConfirmReason::SkipsAhead));
        assert_eq!(s.accept(), commit(5));
    }

    #[test]
    fn cancel_and_accept() {
        let mut s = session(100);
        s.start(ep(&[2], Some(12)), Decision::Allow);
        assert_eq!(s.accept(), commit(2), "Update now skips the countdown");
        let mut s = session(100);
        s.start(ep(&[2], Some(12)), Decision::Allow);
        s.cancel();
        assert_eq!(s.phase(), Phase::Cancelled);
        for _ in 0..200 {
            assert!(s.tick().is_empty());
        }
        let mut s = session(1);
        s.start(
            ep(&[2], Some(12)),
            Decision::Deny(DenyReason::AlreadyWatched),
        );
        assert!(s.accept().is_empty());
        assert!(s.tick().is_empty());
    }

    #[test]
    fn same_episode_keeps_progress() {
        let mut s = session(3);
        s.start(ep(&[2], Some(12)), Decision::Allow);
        s.tick();
        s.tick();
        assert!(s.start(ep(&[2], Some(12)), Decision::Allow).is_empty());
        assert_eq!(s.tick(), commit(2));
        // A different episode starts over.
        s.start(ep(&[3], Some(12)), Decision::Allow);
        assert_eq!(
            s.phase(),
            Phase::Countdown {
                remaining: 3,
                paused: false
            }
        );
    }
}
