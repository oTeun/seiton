//! What the button for the list and the bar on Now Playing say (NP-01, NP-05). Pure.

use seiton_player::{DenyReason, Phase};

use crate::episode_downloads::{EpisodeDownload, WaitReason};
use crate::pages::schedule::card::format_retry_in;
use crate::state::AppState;

/// The episode that plays or is over, next to what the list has.
#[derive(Clone, Copy, Debug)]
pub(super) struct Standing {
    pub phase: Phase,
    /// The first and last episode in the file.
    pub episodes: (u32, u32),
    pub total: Option<u32>,
    /// Watched up to here.
    pub progress: u32,
    /// The list has the anime as completed.
    pub completed: bool,
    /// The episode is over.
    pub over: bool,
    /// The update can be taken back.
    pub undo: bool,
}

/// The one button for the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Watched {
    pub text: String,
    /// It is marked.
    pub on: bool,
    /// A click takes it back. Marked without this, there is nothing to click.
    pub undo: bool,
    /// It waits for a click: more than this episode would be marked.
    pub asks: bool,
}

impl Standing {
    /// `None`: not an episode the list can count.
    pub fn button(self) -> Option<Watched> {
        let (first, last) = self.episodes;
        if last == 0 || self.phase == Phase::Denied(DenyReason::InvalidEpisode) {
            return None;
        }
        let on = match self.phase {
            Phase::Committed | Phase::Denied(DenyReason::AlreadyWatched) => true,
            // Closed a while ago.
            Phase::Idle => last <= self.progress,
            _ => false,
        };
        let skips = !on && first > self.progress + 1;
        let these = |word: &str| match last - first {
            0 => format!("{word} {last}"),
            _ => format!("{word}s {first}\u{2013}{last}"),
        };
        let finished = self.completed && self.total.is_some_and(|t| last >= t);
        let text = if on && finished && (self.over || self.phase == Phase::Committed) {
            "Completed".into()
        } else if on && self.over {
            format!("{} watched", these("Episode"))
        } else if on {
            "Watched".into()
        } else if skips {
            format!("Mark {}\u{2013}{last} watched", self.progress + 1)
        } else if self.over {
            format!("Mark {} watched", these("episode"))
        } else {
            "Mark watched".into()
        };
        Some(Watched {
            text,
            on,
            undo: on && self.undo && self.phase == Phase::Committed,
            asks: skips && !matches!(self.phase, Phase::Watching { .. }),
        })
    }

    /// Where on the bar the episode is marked by itself, in percent.
    pub fn marked_at(self) -> Option<u8> {
        match self.phase {
            Phase::Watching { percent } if !self.over => Some(percent.min(100)),
            _ => None,
        }
    }
}

/// The bar: always how far what is in the middle is.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Bar {
    /// Position and duration.
    Playback(f64, f64),
    /// Seconds until the next episode starts, and how far that is.
    Starts(u64, f32),
    Download {
        text: String,
        done: Option<f32>,
    },
    /// Out of sight; it keeps its place.
    Empty,
}

impl Bar {
    /// `playing`: mpv has an episode open that is not over; then `position` is all that counts.
    pub fn of(
        playing: bool,
        position: Option<(f64, f64)>,
        starts: Option<(u64, f32)>,
        download: Option<&EpisodeDownload>,
    ) -> Self {
        if playing {
            return position
                .filter(|(_, of)| *of > 0.0)
                .map_or(Bar::Empty, |(at, of)| Bar::Playback(at, of));
        }
        match (starts, download) {
            (Some((left, done)), _) => Bar::Starts(left, done),
            (None, Some(d)) if is_shown(d) => Bar::Download {
                text: match d {
                    EpisodeDownload::Running { paused: false, .. } => "Downloading".into(),
                    d => download_text(d),
                },
                done: d.progress(),
            },
            _ => Bar::Empty,
        }
    }
}

/// Between two searches there is nothing to tell but that the episode is missing.
pub(super) fn is_shown(d: &EpisodeDownload) -> bool {
    !matches!(d, EpisodeDownload::Searching { active: false })
}

pub(super) fn percent(done: f32) -> String {
    format!("{}%", (done * 100.0).floor())
}

/// How a download is getting on, in a word or two.
pub(super) fn download_text(d: &EpisodeDownload) -> String {
    match d {
        EpisodeDownload::Searching { .. } => "Searching".into(),
        EpisodeDownload::Waiting(WaitReason::Queued) => "Queued".into(),
        EpisodeDownload::Waiting(WaitReason::DriveOffline(_)) => "Drive offline".into(),
        EpisodeDownload::Waiting(WaitReason::Retry { next_at, .. }) => {
            format_retry_in(*next_at, AppState::now()).to_string()
        }
        EpisodeDownload::Waiting(WaitReason::ClientOffline { .. })
        | EpisodeDownload::ClientOffline { .. } => d.hint().into(),
        EpisodeDownload::Held(_) => "On hold".into(),
        EpisodeDownload::Failed { .. } | EpisodeDownload::TransferFailed { .. } => "Failed".into(),
        EpisodeDownload::Running { paused: true, .. } => "Paused".into(),
        EpisodeDownload::Running { progress, .. } => percent(*progress),
        EpisodeDownload::Downloaded | EpisodeDownload::Complete => "Downloaded".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_torrent::ClientKind;

    /// Episode 9 of 12 plays, 8 are watched.
    fn nine(phase: Phase) -> Standing {
        Standing {
            phase,
            episodes: (9, 9),
            total: Some(12),
            progress: 8,
            completed: false,
            over: false,
            undo: false,
        }
    }

    fn says(s: Standing) -> (String, bool, bool, bool) {
        let b = s.button().unwrap();
        (b.text, b.on, b.undo, b.asks)
    }

    fn is(text: &str, on: bool, undo: bool, asks: bool) -> (String, bool, bool, bool) {
        (text.into(), on, undo, asks)
    }

    const WATCHING: Phase = Phase::Watching { percent: 85 };

    #[test]
    fn the_button_follows_the_episode() {
        let to_mark = is("Mark watched", false, false, false);
        for phase in [
            WATCHING,
            Phase::Cancelled,
            Phase::Denied(DenyReason::OutsideLibrary),
        ] {
            assert_eq!(says(nine(phase)), to_mark, "{phase:?}");
        }
        let marked = Standing {
            progress: 9,
            undo: true,
            ..nine(Phase::Committed)
        };
        assert_eq!(says(marked), is("Watched", true, true, false));
        let over = Standing {
            over: true,
            ..marked
        };
        assert_eq!(says(over), is("Episode 9 watched", true, true, false));
        // Undo is gone 30 seconds after mpv closed.
        let later = Standing {
            phase: Phase::Idle,
            undo: false,
            ..over
        };
        assert_eq!(says(later), is("Episode 9 watched", true, false, false));
        let undone = Standing {
            progress: 8,
            ..later
        };
        assert_eq!(
            says(undone),
            is("Mark episode 9 watched", false, false, false)
        );
        // Watched before: nothing to undo.
        let before = Standing {
            progress: 11,
            ..nine(Phase::Denied(DenyReason::AlreadyWatched))
        };
        assert_eq!(says(before), is("Watched", true, false, false));
        // An opening, a special.
        assert_eq!(
            nine(Phase::Denied(DenyReason::InvalidEpisode)).button(),
            None
        );
    }

    #[test]
    fn skipping_ahead_waits_for_a_click() {
        for phase in [
            Phase::Confirming { due: false },
            Phase::Confirming { due: true },
            Phase::Denied(DenyReason::SkipsAhead),
            Phase::Cancelled,
        ] {
            let s = Standing {
                episodes: (11, 11),
                ..nine(phase)
            };
            assert_eq!(
                says(s),
                is("Mark 9\u{2013}11 watched", false, false, true),
                "{phase:?}"
            );
            assert_eq!(s.marked_at(), None);
        }
    }

    #[test]
    fn the_last_episode_and_two_in_one_file() {
        let last = Standing {
            episodes: (12, 12),
            progress: 12,
            completed: true,
            undo: true,
            ..nine(Phase::Committed)
        };
        assert_eq!(says(last), is("Completed", true, true, false));
        let two = Standing {
            episodes: (9, 10),
            progress: 10,
            over: true,
            undo: true,
            ..nine(Phase::Committed)
        };
        assert_eq!(
            says(two),
            is("Episodes 9\u{2013}10 watched", true, true, false)
        );
        // Watching an old one of a completed anime completes nothing.
        let old = Standing {
            progress: 12,
            completed: true,
            over: true,
            ..nine(Phase::Idle)
        };
        assert_eq!(says(old).0, "Episode 9 watched");
    }

    #[test]
    fn the_check_is_on_the_bar_only_when_it_happens_by_itself() {
        assert_eq!(nine(WATCHING).marked_at(), Some(85));
        for phase in [
            Phase::Idle,
            Phase::Committed,
            Phase::Cancelled,
            Phase::Denied(DenyReason::OutsideLibrary),
            Phase::Denied(DenyReason::AlreadyWatched),
        ] {
            assert_eq!(nine(phase).marked_at(), None, "{phase:?}");
        }
    }

    #[test]
    fn the_bar_is_about_what_is_in_the_middle() {
        let running = |paused| EpisodeDownload::Running {
            progress: 0.629,
            paused,
            download_speed: 0,
            eta: None,
            client: ClientKind::QBittorrent,
            hash: String::new(),
        };
        let at = Some((60.0, 1440.0));
        // While it plays, also with another episode in the middle.
        let playing = Bar::of(true, at, None, Some(&running(false)));
        assert_eq!(playing, Bar::Playback(60.0, 1440.0));
        // mpv has not told the duration yet.
        assert_eq!(Bar::of(true, Some((0.0, 0.0)), None, None), Bar::Empty);
        assert_eq!(
            Bar::of(false, at, Some((7, 0.3)), None),
            Bar::Starts(7, 0.3)
        );
        let download = |d: &EpisodeDownload| match Bar::of(false, None, None, Some(d)) {
            Bar::Download { text, done } => (text, done.map(percent)),
            other => panic!("{other:?}"),
        };
        let some = |text: &str, done: &str| (text.to_string(), Some(done.to_string()));
        assert_eq!(download(&running(false)), some("Downloading", "62%"));
        assert_eq!(download(&running(true)), some("Paused", "62%"));
        let searching = |active| EpisodeDownload::Searching { active };
        assert_eq!(download(&searching(true)), ("Searching".into(), None));
        let between = searching(false);
        assert_eq!(Bar::of(false, None, None, Some(&between)), Bar::Empty);
        assert_eq!(Bar::of(false, None, None, None), Bar::Empty);
    }
}
