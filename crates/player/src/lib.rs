//! seiton-player: mpv only (DET-01/05/06/13/17/18, NP-02..09).
//!
//! * [`session`]: the pure now-playing update session (decision + phases + triggers).
//! * [`mpv`]: JSON IPC client with reconnect polling, folded into [`mpv::PlayerEvent`]s; opens
//!   files in the mpv it is connected to.
//! * [`countdown`]: when the next episode starts by itself (pure).
//! * [`launch`]: start mpv with `--input-ipc-server`, and the `mpv.conf` helper.
//! * [`resume`]: when to save resume positions and where to start again (#146).
//! * [`thumbnail`]: one frame of a file as an episode thumbnail (#147).

pub mod chapters;
pub mod countdown;
pub mod launch;
pub mod libmpv;
pub mod mpv;
pub mod resume;
pub mod session;
pub mod thumbnail;

pub use chapters::{
    SKIP_AHEAD_SECS, SkipKind, SkipSegment, active_skip, classify_chapter, ending_chapter_start,
    next_episode_prompt_at, skip_ahead,
};

pub use countdown::{Around, Countdown};
pub use launch::{ConfResult, LaunchConfig};
pub use libmpv::{
    Chapter, EmbeddedCommand, EmbeddedEvent, EmbeddedHandle, EmbeddedPlayer, LibMpvError,
    SharedFrame, Track, TrackKind, TrackPreference, VideoFrame,
};
pub use mpv::{Load, MpvState, PlayerCommand, PlayerEvent, Stop, WatchConfig, ipc_path};
pub use session::{
    AheadPolicy, Decision, DenyReason, NowPlayingSession, Output, Phase, PlayingEpisode,
    SessionConfig, decide, goes_back,
};
