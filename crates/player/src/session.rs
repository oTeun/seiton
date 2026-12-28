//! Now-playing update session (NP-02..09): whether and when the playing episode is written to
//! the list. Pure: driven by player position events, no timers or IO.
//!
//! Port of Taiga v2 `track/update_decision.cpp` + `update_session.cpp`, simplified to
//! Seiton's percent-watched trigger (NP-09, strict `>`; the first position after a file change
//! never fires, like Seanime) and the episode-ahead policy (SET-REC-02).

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// The episode skips ahead of the next one and the policy is "confirm".
    Confirm,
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

/// NP-03, MATCH-13: Taiga `decideUpdate` plus the ahead policy.
pub fn decide(
    ep: &PlayingEpisode,
    entry: Option<&ListEntry>,
    library_only: bool,
    ahead: AheadPolicy,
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
            AheadPolicy::Confirm => Decision::Confirm,
            AheadPolicy::Ignore => Decision::Deny(DenyReason::SkipsAhead),
        };
    }
    Decision::Allow
}

/// Whether writing `number` would take progress back: never for a watched episode, except in a
/// rewatch (#431).
pub fn goes_back(entry: Option<&ListEntry>, number: u32) -> bool {
    entry.is_some_and(|e| {
        !e.pending_delete && e.status != ListStatus::Repeating && number < e.progress
    })
}

/// Session settings (SET-REC-03): the NP-09 percent trigger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionConfig {
    /// Percent of the episode that triggers the update (1-100).
    pub percent: u8,
}

impl Default for SessionConfig {
    fn default() -> Self {
        SessionConfig { percent: 85 }
    }
}

/// Visible state of the session (drives the now-playing bar and page).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Denied(DenyReason),
    /// Waiting until this percent of the episode is watched.
    Watching {
        percent: u8,
    },
    /// Skipping ahead: waiting for the user to confirm, `due` once the percent is watched.
    Confirming {
        due: bool,
    },
    Committed,
    Cancelled,
}

/// What the owner must do after feeding an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// Write episode `number` of `anime_id` to the list now.
    Commit { anime_id: AnimeId, number: u32 },
    /// A skip-ahead confirmation became due: notify if the window is inactive (NP-07).
    ConfirmationRequested,
}

/// The update session for the media currently playing.
#[derive(Clone, Debug)]
pub struct NowPlayingSession {
    config: SessionConfig,
    episode: Option<PlayingEpisode>,
    decision: Option<Decision>,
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

    /// The list entry of the playing anime changed (#431). An update that is now due comes with
    /// the next position.
    pub fn redecide(&mut self, decision: Decision) {
        if self.episode.is_some() {
            self.decision = Some(decision);
        }
    }

    /// Unrecognized media or nothing playing.
    pub fn clear(&mut self) {
        *self = NowPlayingSession::new(self.config.clone());
    }

    /// mpv `time-pos` / `duration`.
    pub fn position(&mut self, time_pos: f64, duration: f64) -> Vec<Output> {
        if self.episode.is_none() || duration <= 0.0 || !time_pos.is_finite() {
            return Vec::new();
        }
        let first = !self.seen_position;
        self.seen_position = true;
        let ratio = time_pos / duration;
        if !first && ratio > f64::from(self.config.percent.clamp(1, 100)) / 100.0 {
            self.percent_reached = true;
        }
        // Also when it was reached before: the decision can have changed since.
        self.evaluate()
    }

    /// The player closed (or stopped playing this file).
    pub fn media_closed(&mut self) -> Vec<Output> {
        // A due confirmation stays on screen after the player closes.
        if matches!(self.phase(), Phase::Confirming { due: true }) {
            return Vec::new();
        }
        let keep = matches!(self.phase(), Phase::Committed);
        if !keep {
            self.clear();
        }
        Vec::new()
    }

    /// "Mark watched" / "Update to N": commit, also what is never updated by itself because it is
    /// outside the library or skips ahead.
    pub fn accept(&mut self) -> Vec<Output> {
        use DenyReason::{AlreadyWatched, InvalidEpisode};
        match self.decision {
            None | Some(Decision::Deny(AlreadyWatched | InvalidEpisode)) => Vec::new(),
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

    /// Undo a committed update while playback is still open: move to Cancelled so further
    /// position reports do not commit it again.
    pub fn uncommit(&mut self) {
        if self.committed {
            self.committed = false;
            self.dismissed = true;
        }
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
            (Some(Decision::Allow), false, false) if self.percent_reached => self.commit(),
            (Some(Decision::Confirm), false, false) if self.percent_reached && !self.notified => {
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
            Decision::Allow => Phase::Watching {
                percent: self.config.percent.clamp(1, 100),
            },
            Decision::Confirm => Phase::Confirming {
                due: self.percent_reached,
            },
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
        decide(e, entry_, false, AheadPolicy::Confirm)
    }

    fn commit(n: u32) -> Vec<Output> {
        vec![Output::Commit {
            anime_id: AnimeId(1),
            number: n,
        }]
    }

    #[test]
    fn decisions() {
        let watching = entry(4, ListStatus::Current);
        assert_eq!(dec(&ep(&[5], Some(12)), Some(&watching)), Decision::Allow);
        assert_eq!(dec(&ep(&[5], None), None), Decision::Confirm);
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
            Decision::Confirm
        );
    }

    #[test]
    fn policies() {
        let e = ep(&[9], Some(12));
        assert_eq!(decide(&e, None, false, AheadPolicy::Allow), Decision::Allow);
        assert_eq!(
            decide(&e, None, false, AheadPolicy::Ignore),
            Decision::Deny(DenyReason::SkipsAhead)
        );
        let mut outside = ep(&[1], Some(12));
        outside.outside_library = true;
        assert_eq!(
            decide(&outside, None, true, AheadPolicy::Confirm),
            Decision::Deny(DenyReason::OutsideLibrary)
        );
    }

    #[test]
    fn percent_trigger_is_strict_and_skips_the_first_position() {
        let mut s = NowPlayingSession::new(SessionConfig { percent: 80 });
        s.start(ep(&[2], Some(12)), Decision::Allow);
        // Resuming a file at 90 %: the first position never fires.
        assert!(s.position(1300.0, 1440.0).is_empty());
        // Exactly 80 % does not fire (strict >).
        assert!(s.position(1152.0, 1440.0).is_empty());
        assert_eq!(s.position(1160.0, 1440.0), commit(2));
        assert_eq!(s.phase(), Phase::Committed);
        // Commits once.
        assert!(s.position(1300.0, 1440.0).is_empty());
    }

    #[test]
    fn default_waits_for_85_percent() {
        let mut s = NowPlayingSession::new(SessionConfig::default());
        assert!(s.start(ep(&[2], Some(12)), Decision::Allow).is_empty());
        assert_eq!(s.phase(), Phase::Watching { percent: 85 });
        assert!(s.position(10.0, 1440.0).is_empty());
        // 80 % is not enough; past 85 % updates automatically.
        assert!(s.position(1160.0, 1440.0).is_empty());
        assert_eq!(s.position(1230.0, 1440.0), commit(2));
        assert_eq!(s.phase(), Phase::Committed);
    }

    #[test]
    fn confirmations_for_skip_ahead_only() {
        let mut s = NowPlayingSession::new(SessionConfig::default());
        s.start(ep(&[5], Some(12)), Decision::Confirm);
        assert_eq!(s.phase(), Phase::Confirming { due: false });
        assert!(s.position(10.0, 1440.0).is_empty());
        assert_eq!(
            s.position(1230.0, 1440.0),
            vec![Output::ConfirmationRequested]
        );
        assert_eq!(s.phase(), Phase::Confirming { due: true });
        assert!(s.position(1300.0, 1440.0).is_empty(), "asks once");
        // Still asking after the player closes.
        assert!(s.media_closed().is_empty());
        assert_eq!(s.phase(), Phase::Confirming { due: true });
        assert_eq!(s.accept(), commit(5));
        assert_eq!(s.phase(), Phase::Committed);
    }

    #[test]
    fn closing_a_skip_ahead_before_the_threshold_asks_nothing() {
        let mut s = NowPlayingSession::new(SessionConfig::default());
        assert!(s.start(ep(&[5], Some(12)), Decision::Confirm).is_empty());
        assert!(s.position(10.0, 1440.0).is_empty());
        assert!(s.position(700.0, 1440.0).is_empty());
        assert_eq!(s.phase(), Phase::Confirming { due: false });
        assert!(s.media_closed().is_empty());
        assert_eq!(s.phase(), Phase::Idle);
        assert!(s.episode().is_none());

        // "Update to 5" on the page works before the threshold.
        s.start(ep(&[5], Some(12)), Decision::Confirm);
        assert_eq!(s.accept(), commit(5));
    }

    #[test]
    fn cancel_accept_and_uncommit() {
        let mut s = NowPlayingSession::new(SessionConfig::default());
        s.start(ep(&[2], Some(12)), Decision::Allow);
        assert_eq!(s.accept(), commit(2), "commits immediately");
        s.uncommit();
        assert_eq!(s.phase(), Phase::Cancelled);
        // Further playback does not re-commit after Undo.
        assert!(s.position(10.0, 1440.0).is_empty());
        assert!(s.position(1300.0, 1440.0).is_empty());

        let mut s = NowPlayingSession::new(SessionConfig::default());
        s.start(ep(&[2], Some(12)), Decision::Allow);
        s.cancel();
        assert_eq!(s.phase(), Phase::Cancelled);
        assert!(s.position(10.0, 1440.0).is_empty());
        assert!(s.position(1300.0, 1440.0).is_empty());

        let mut s = NowPlayingSession::new(SessionConfig::default());
        s.start(
            ep(&[2], Some(12)),
            Decision::Deny(DenyReason::AlreadyWatched),
        );
        assert!(s.accept().is_empty());

        // Only by a click, and not again by itself once that is undone.
        for reason in [DenyReason::OutsideLibrary, DenyReason::SkipsAhead] {
            let mut s = NowPlayingSession::new(SessionConfig::default());
            s.start(ep(&[2], Some(12)), Decision::Deny(reason));
            assert!(s.position(10.0, 1440.0).is_empty());
            assert!(s.position(1300.0, 1440.0).is_empty());
            assert_eq!(s.accept(), commit(2));
            assert_eq!(s.phase(), Phase::Committed);
            s.uncommit();
            assert_eq!(s.phase(), Phase::Denied(reason));
            assert!(s.position(1310.0, 1440.0).is_empty());
        }
    }

    #[test]
    fn same_episode_keeps_progress() {
        let mut s = NowPlayingSession::new(SessionConfig::default());
        s.start(ep(&[2], Some(12)), Decision::Allow);
        assert!(s.position(10.0, 1440.0).is_empty());
        assert!(s.start(ep(&[2], Some(12)), Decision::Allow).is_empty());
        // `seen_position` was kept, so the next position past 85 % commits.
        assert_eq!(s.position(1230.0, 1440.0), commit(2));
        // A different episode starts over.
        s.start(ep(&[3], Some(12)), Decision::Allow);
        assert_eq!(s.phase(), Phase::Watching { percent: 85 });
    }

    /// #431: the list changes while the episode plays.
    #[test]
    fn a_changed_entry_decides_again() {
        let at = |progress, status| {
            let mut e = ListEntry::new(AnimeId(1));
            (e.progress, e.status) = (progress, status);
            e
        };
        let redecide = |s: &mut NowPlayingSession, e: &ListEntry| {
            let ep = s.episode().unwrap();
            s.redecide(decide(ep, Some(e), false, AheadPolicy::Confirm));
        };
        let play = |entry: &ListEntry, n: u32| {
            let ep = ep(&[n], Some(12));
            let decision = decide(&ep, Some(entry), false, AheadPolicy::Confirm);
            let mut s = NowPlayingSession::new(SessionConfig::default());
            s.start(ep, decision);
            s.position(0.0, 100.0);
            s
        };

        // Episode 5 plays, and another device is already at 8.
        let mut s = play(&at(4, ListStatus::Current), 5);
        redecide(&mut s, &at(8, ListStatus::Current));
        assert_eq!(s.phase(), Phase::Denied(DenyReason::AlreadyWatched));
        assert!(s.position(95.0, 100.0).is_empty());

        // Rewatch, chosen after the percentage was reached: the next position updates the list.
        let mut s = play(&at(12, ListStatus::Completed), 1);
        assert!(s.position(95.0, 100.0).is_empty());
        redecide(&mut s, &at(0, ListStatus::Repeating));
        let commit = Output::Commit {
            anime_id: AnimeId(1),
            number: 1,
        };
        assert_eq!(s.position(96.0, 100.0), vec![commit]);
        // Its own update changes the entry too, and says nothing new.
        redecide(&mut s, &at(1, ListStatus::Repeating));
        assert_eq!(s.phase(), Phase::Committed);
        assert!(s.position(97.0, 100.0).is_empty());

        assert!(goes_back(Some(&at(8, ListStatus::Current)), 5));
        assert!(!goes_back(Some(&at(8, ListStatus::Repeating)), 5));
        assert!(!goes_back(Some(&at(4, ListStatus::Current)), 5));
        assert!(!goes_back(None, 5));
    }
}
