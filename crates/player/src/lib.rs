//! seiton-player: mpv only (DET-01/05/06/13/17/18, NP-02..09).
//!
//! * [`session`]: the pure now-playing update session (decision + phases + triggers).
//! * [`mpv`]: JSON IPC client with reconnect polling, folded into [`mpv::PlayerEvent`]s.
//! * [`launch`]: start mpv with `--input-ipc-server`, and the `mpv.conf` helper.

pub mod launch;
pub mod mpv;
pub mod notify;
pub mod session;

pub use launch::{ConfResult, LaunchConfig};
pub use mpv::{MpvState, PlayerEvent, ipc_path};
pub use session::{
    AheadPolicy, ConfirmReason, Decision, DenyReason, NowPlayingSession, Output, Phase,
    PlayingEpisode, SessionConfig, decide,
};
