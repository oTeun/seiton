//! Built-in libmpv player runtime wired into [`AppState`] (#406, #408, #409).
//!
//! Lazily loads `libmpv` only on first playback so cold start is untouched (#405). Feeds the exact
//! same [`seiton_player::PlayerEvent`]s into `AppState::on_player_event` so `NowPlayingSession`,
//! the 85% trigger and resume positions work unchanged. Emits [`VideoFrameTick`] when a new frame
//! lands so only the player page redraws per video frame.

use std::collections::BTreeMap;
use std::path::PathBuf;

use gpui::{Context, EventEmitter};
use seiton_core::AnimeId;
use seiton_player::{
    Chapter, EmbeddedCommand, EmbeddedEvent, EmbeddedHandle, EmbeddedPlayer, PlayerEvent, Track,
    TrackKind, TrackPreference,
};
use seiton_store::settings::PlayerBackend;
use seiton_ui::video::VideoSurface;
use serde::{Deserialize, Serialize};

use crate::nav::Page;
use crate::state::{AppState, OrLog};

/// KV key in SQLite storing per-anime subtitle and audio track preferences (#409).
const TRACK_PREFS_KV: &str = "player.tracks";

/// Emitted whenever a new decoded video frame is ready in [`BuiltinPlayer::surface`].
/// Only `PlayerPage` subscribes so video playback never redraws the rest of the app.
#[derive(Clone, Copy, Debug)]
pub struct VideoFrameTick;

impl EventEmitter<VideoFrameTick> for AppState {}

/// Persisted subtitle / audio track preference for one anime (#409).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedTrackPref {
    pub lang: Option<String>,
    pub title: Option<String>,
    pub disabled: bool,
}

impl From<&TrackPreference> for SavedTrackPref {
    fn from(p: &TrackPreference) -> Self {
        Self {
            lang: p.lang.clone(),
            title: p.title.clone(),
            disabled: p.disabled,
        }
    }
}

impl From<&SavedTrackPref> for TrackPreference {
    fn from(p: &SavedTrackPref) -> Self {
        Self {
            lang: p.lang.clone(),
            title: p.title.clone(),
            disabled: p.disabled,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimeTracks {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub: Option<SavedTrackPref>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<SavedTrackPref>,
}

/// Runtime state of the built-in libmpv player stored on [`AppState`].
pub struct BuiltinPlayer {
    /// Lazily spawned libmpv engine handle.
    handle: Option<EmbeddedHandle>,
    /// True while the built-in player owns active playback (external mpv events are ignored, #406).
    pub active: bool,
    /// Latest rendered video frame (BGRA -> GPUI RenderImage).
    pub surface: VideoSurface,
    pub tracks: Vec<Track>,
    pub chapters: Vec<Chapter>,
    pub volume: f64,
    pub muted: bool,
    pub video_size: Option<(u32, u32)>,
    /// Per-anime remembered subtitle & audio track choices (#409).
    track_prefs: BTreeMap<u32, AnimeTracks>,
    prefs_loaded: bool,
}

impl Default for BuiltinPlayer {
    fn default() -> Self {
        Self {
            handle: None,
            active: false,
            surface: VideoSurface::new(),
            tracks: Vec::new(),
            chapters: Vec::new(),
            volume: 100.0,
            muted: false,
            video_size: None,
            track_prefs: BTreeMap::new(),
            prefs_loaded: false,
        }
    }
}

impl BuiltinPlayer {
    /// Whether this build has the `builtin-player` feature enabled (#397).
    pub const fn compiled() -> bool {
        cfg!(feature = "builtin-player")
    }

    pub fn send(&self, cmd: EmbeddedCommand) {
        if let Some(h) = &self.handle {
            h.send(cmd);
        }
    }

    pub fn handle(&self) -> Option<EmbeddedHandle> {
        self.handle.clone()
    }
}

impl AppState {
    /// Whether episodes should open in the built-in player right now.
    pub fn uses_builtin_player(&self) -> bool {
        BuiltinPlayer::compiled() && self.settings.mpv.backend == PlayerBackend::Builtin
    }

    fn ensure_track_prefs_loaded(&mut self) {
        if self.builtin.prefs_loaded {
            return;
        }
        self.builtin.prefs_loaded = true;
        if let Some(raw) = self
            .services
            .store
            .kv_get(TRACK_PREFS_KV)
            .or_log("the player track preferences")
            && let Ok(map) = serde_json::from_str::<BTreeMap<u32, AnimeTracks>>(&raw)
        {
            self.builtin.track_prefs = map;
        }
    }

    fn save_track_prefs(&self) {
        if let Ok(json) = serde_json::to_string(&self.builtin.track_prefs) {
            self.services
                .store
                .kv_set(TRACK_PREFS_KV, &json)
                .or_log("the player track preferences");
        }
    }

    /// Lazily start the libmpv engine and spawn its event pump into `AppState`.
    fn ensure_builtin_engine(&mut self, cx: &mut Context<Self>) -> Result<EmbeddedHandle, String> {
        if let Some(h) = &self.builtin.handle {
            return Ok(h.clone());
        }
        let (player, rx) = EmbeddedPlayer::start().map_err(|e| e.to_string())?;
        let handle = player.handle();
        let volume = f64::from(self.settings.mpv.volume.clamp(0, 150));
        self.builtin.volume = volume;
        handle.send(EmbeddedCommand::SetVolume(volume));
        self.builtin.handle = Some(handle.clone());

        let frame_source = handle.shared_frame();
        cx.spawn(async move |this, cx| {
            while let Ok(ev) = rx.recv().await {
                let res = this.update(cx, |s, cx| {
                    s.on_embedded_event(ev, &frame_source, cx);
                });
                if res.is_err() {
                    break;
                }
            }
            let _ = this.update(cx, |s, cx| {
                s.builtin.handle = None;
                if s.builtin.active {
                    s.builtin.active = false;
                    s.builtin.surface.clear(cx);
                    cx.notify();
                }
            });
        })
        .detach();

        Ok(handle)
    }

    /// Open `path` in the built-in player, resuming at `start` seconds if set (#406, #408, #409).
    pub(crate) fn open_in_builtin(
        &mut self,
        id: AnimeId,
        path: PathBuf,
        start: Option<f64>,
        cx: &mut Context<Self>,
    ) {
        self.ensure_track_prefs_loaded();
        let handle = match self.ensure_builtin_engine(cx) {
            Ok(h) => h,
            Err(err) => {
                self.flash(err, true);
                cx.notify();
                return;
            }
        };
        let saved = self.builtin.track_prefs.get(&id.0).cloned();
        let sub_pref = saved
            .as_ref()
            .and_then(|t| t.sub.as_ref())
            .map(TrackPreference::from);
        let audio_pref = saved
            .as_ref()
            .and_then(|t| t.audio.as_ref())
            .map(TrackPreference::from);

        self.builtin.active = true;
        self.builtin.tracks.clear();
        self.builtin.chapters.clear();
        self.now.started = Some(path.clone());
        self.now.countdown.reset();
        handle.send(EmbeddedCommand::Load {
            path: path.to_string_lossy().into_owned(),
            start: start.unwrap_or(0.0),
            sub_pref,
            audio_pref,
        });
        self.navigate(Page::Player, cx);
        cx.notify();
    }

    fn on_embedded_event(
        &mut self,
        ev: EmbeddedEvent,
        frame_source: &seiton_player::SharedFrame,
        cx: &mut Context<Self>,
    ) {
        match ev {
            EmbeddedEvent::Player(pe) => {
                // Only process built-in player events while it is active (or stopping).
                if self.builtin.active
                    || matches!(pe, PlayerEvent::Stopped(_) | PlayerEvent::Disconnected)
                {
                    self.on_player_event(pe, cx);
                }
            }
            EmbeddedEvent::FrameReady(seq) => {
                if !self.builtin.active {
                    return;
                }
                if let Some(frame) = frame_source.latest()
                    && frame.seq >= seq
                {
                    let bytes = (*frame.bytes).clone();
                    if self
                        .builtin
                        .surface
                        .update(frame.width, frame.height, bytes, frame.seq, cx)
                    {
                        cx.emit(VideoFrameTick);
                    }
                }
            }
            EmbeddedEvent::TracksChanged(tracks) => {
                self.builtin.tracks = tracks;
                cx.notify();
            }
            EmbeddedEvent::ChaptersChanged(chapters) => {
                self.builtin.chapters = chapters;
                cx.notify();
            }
            EmbeddedEvent::VolumeChanged { volume, muted } => {
                self.builtin.volume = volume;
                self.builtin.muted = muted;
                cx.notify();
            }
            EmbeddedEvent::VideoSizeChanged { width, height } => {
                self.builtin.video_size = Some((width, height));
                cx.notify();
            }
            EmbeddedEvent::Error(msg) => {
                self.flash(msg, true);
                cx.notify();
            }
        }
    }

    pub fn builtin_toggle_pause(&self) {
        if self.builtin.active {
            self.builtin.send(EmbeddedCommand::TogglePause);
        }
    }

    pub fn builtin_seek_relative(&self, delta: f64) {
        if self.builtin.active {
            self.builtin.send(EmbeddedCommand::SeekRelative(delta));
        }
    }

    pub fn builtin_set_volume(&mut self, volume: f64, cx: &mut Context<Self>) {
        let vol = volume.clamp(0.0, 150.0);
        self.builtin.volume = vol;
        self.settings.mpv.volume = vol.round() as u8;
        self.save_settings();
        if self.builtin.active {
            self.builtin.send(EmbeddedCommand::SetVolume(vol));
            if self.builtin.muted && vol > 0.0 {
                self.builtin.muted = false;
                self.builtin.send(EmbeddedCommand::SetMute(false));
            }
        }
        cx.notify();
    }

    pub fn builtin_toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.builtin.muted = !self.builtin.muted;
        if self.builtin.active {
            self.builtin
                .send(EmbeddedCommand::SetMute(self.builtin.muted));
        }
        cx.notify();
    }

    /// Select a subtitle track (`None` = Off) and remember the choice for this anime (#409).
    pub fn builtin_set_sub_track(&mut self, id: Option<i64>, cx: &mut Context<Self>) {
        self.builtin.send(EmbeddedCommand::SetSubTrack(id));
        let pref = match id {
            None => SavedTrackPref::from(&TrackPreference::off()),
            Some(tid) => self
                .builtin
                .tracks
                .iter()
                .find(|t| t.kind == TrackKind::Sub && t.id == tid)
                .map(|t| SavedTrackPref::from(&TrackPreference::from_track(t)))
                .unwrap_or_default(),
        };
        if let Some(rec) = &self.now.recognized {
            let aid = rec.anime_id.0;
            self.ensure_track_prefs_loaded();
            self.builtin.track_prefs.entry(aid).or_default().sub = Some(pref);
            self.save_track_prefs();
        }
        cx.notify();
    }

    /// Select an audio track and remember the choice for this anime (#409).
    pub fn builtin_set_audio_track(&mut self, id: i64, cx: &mut Context<Self>) {
        self.builtin.send(EmbeddedCommand::SetAudioTrack(id));
        if let Some(track) = self
            .builtin
            .tracks
            .iter()
            .find(|t| t.kind == TrackKind::Audio && t.id == id)
        {
            let pref = SavedTrackPref::from(&TrackPreference::from_track(track));
            if let Some(rec) = &self.now.recognized {
                let aid = rec.anime_id.0;
                self.ensure_track_prefs_loaded();
                self.builtin.track_prefs.entry(aid).or_default().audio = Some(pref);
                self.save_track_prefs();
            }
        }
        cx.notify();
    }

    /// Stop watching in the built-in player (`Q` or `Esc`, #408): save position, stop libmpv,
    /// release the video frame and return to the previous page.
    pub fn stop_builtin_player(&mut self, cx: &mut Context<Self>) {
        if self.builtin.active {
            self.save_position(true);
            self.now.stopping = true;
            self.builtin.active = false;
            self.builtin.send(EmbeddedCommand::Stop);
            self.builtin.surface.clear(cx);
            self.builtin.tracks.clear();
            self.builtin.chapters.clear();
        }
        if self.page() == Page::Player {
            self.leave_player(cx);
        }
        cx.notify();
    }
}
