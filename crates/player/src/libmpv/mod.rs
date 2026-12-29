//! Built-in libmpv player engine (#405, #406).
//!
//! Dynamically loads `libmpv` only when playback starts so cold start stays under budget and a
//! missing library degrades cleanly to external mpv. Emits the same [`crate::PlayerEvent`]s as
//! the external mpv IPC client so `session.rs`, resume tracking and the 85% trigger work
//! unchanged.

mod engine;
mod ffi;
mod model;

pub use engine::{EmbeddedCommand, EmbeddedEvent, EmbeddedHandle, EmbeddedPlayer};
pub use ffi::LibMpvError;
pub use model::{
    Chapter, SharedFrame, Track, TrackKind, TrackPreference, VideoFrame, fit_frame_size, pick_track,
};
