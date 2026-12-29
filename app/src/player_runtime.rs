//! Built-in libmpv player runtime wired into [`AppState`] (#406, #408, #409).
//!
//! Lazily loads `libmpv` only on first playback so cold start is untouched (#405). Feeds the exact
//! same [`seiton_player::PlayerEvent`]s into `AppState::on_player_event` so `NowPlayingSession`,
//! the 85% trigger and resume positions work unchanged. Emits [`VideoFrameTick`] when a new frame
//! lands so only the player page redraws per video frame.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{Context, EventEmitter};
use seiton_core::AnimeId;
use seiton_player::{
    Chapter, EmbeddedCommand, EmbeddedEvent, EmbeddedHandle, EmbeddedPlayer, PlayerEvent, Track,
    TrackKind, TrackPreference,
};
use seiton_store::settings::PlayerBackend;
use seiton_torrent::builtin::{DownloadingFile, StreamHandle, StreamStats};
use seiton_torrent::stream_play::{SlowReason, StreamHealth, StreamHealthTracker};
use seiton_ui::video::VideoSurface;
use serde::{Deserialize, Serialize};

use crate::nav::Page;
use crate::playing::StreamIdentity;
use crate::state::{AppState, OrLog};
use seiton_torrent::preload::{PreloadAction, PreloadInput, buffer_ahead_secs, decide_preload};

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

/// Active local HTTP Range stream serving a downloading episode (#398, #399, #401, #412).
pub struct ActiveStream {
    pub handle: StreamHandle,
    /// The torrent it reads.
    pub hash: String,
    pub anime_id: AnimeId,
    pub episode: u32,
    pub stats: StreamStats,
    pub health: StreamHealthTracker,
    pub too_slow: Option<SlowReason>,
    /// It has begun, and stands still because what comes next is not there yet.
    pub stalled: bool,
    still: Still,
    epoch: u64,
}

/// Looks taken each second at which the position was the same. mpv does not call it waiting when
/// it jumped to a part that is not there.
#[derive(Debug, Default)]
struct Still {
    at: Option<f64>,
    looks: u32,
}

impl Still {
    /// Whether the video, which should go on (`plays`), has stood still. One look says nothing:
    /// it can come just before the next position.
    fn look(&mut self, at: Option<f64>, plays: bool) -> bool {
        if plays && at.is_some() && at == self.at {
            self.looks += 1;
        } else {
            self.looks = 0;
        }
        self.at = at;
        self.looks >= 2
    }
}

/// An episode that is to play and has nothing to show yet (#400, #412).
#[derive(Clone, Copy, Debug)]
pub struct PendingStream {
    pub anime_id: AnimeId,
    pub episode: u32,
    pub step: PendingStep,
}

/// How far a [`PendingStream`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingStep {
    /// Looking for a release.
    Searching,
    /// No release is clearly the one: the user picks it.
    Pick,
    /// The client gets the torrent ready.
    Connecting,
}

/// The next episode, asked to be preloaded while the one before it plays (#415).
pub struct NextPreload {
    episode: (AnimeId, u32),
    asked: Instant,
    paused: bool,
}

/// Asking again for the same episode does nothing while its preload is there, and tries again
/// when there was no clear release.
const ASK_PRELOAD_AGAIN: Duration = Duration::from_secs(3600);

/// Runtime state of the built-in libmpv player stored on [`AppState`].
pub struct BuiltinPlayer {
    /// Lazily spawned libmpv engine handle.
    handle: Option<EmbeddedHandle>,
    /// True while the built-in player owns active playback (external mpv events are ignored, #406).
    pub active: bool,
    /// The player is full screen: the video over everything, and the window over the screen. Else
    /// it is in the card of the Now Playing page. There is nothing in between (#408).
    pub theater: bool,
    /// The user put the player in the card: the next episode starts there too. Not when it went
    /// there by itself at the ending.
    keep_docked: bool,
    /// Active local HTTP Range stream when playing a downloading episode (#399, #412).
    pub stream: Option<ActiveStream>,
    /// The episode that plays as soon as there is something of it (#400, #412).
    pub pending_stream: Option<PendingStream>,
    next_preload: Option<NextPreload>,
    stream_epoch: u64,
    /// Monotonic epoch bumped on every play, stream start, or stop so stale async results
    /// (`open_stream`, `search_and_start_stream`, `wait_and_stream_episode`) never take over.
    pub(crate) playback_epoch: u64,
    /// True while libmpv reports `paused-for-cache` mid-stream (#401, #412).
    pub buffering: bool,
    /// libmpv was told to open another file: frames that still come are of the one before it.
    loading: bool,
    /// Latest rendered video frame (BGRA -> GPUI RenderImage).
    pub surface: VideoSurface,
    /// Single deduplicated render size sent to libmpv across both theater and docked card views.
    last_render_size: std::sync::Arc<std::sync::Mutex<(u32, u32)>>,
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
            theater: false,
            keep_docked: false,
            stream: None,
            pending_stream: None,
            next_preload: None,
            stream_epoch: 0,
            playback_epoch: 0,
            buffering: false,
            loading: false,
            surface: VideoSurface::new(),
            last_render_size: std::sync::Arc::new(std::sync::Mutex::new((0, 0))),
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

    /// It plays an episode, or is about to.
    pub fn is_on(&self) -> bool {
        self.active || self.pending_stream.is_some()
    }

    pub fn send(&self, cmd: EmbeddedCommand) {
        if let Some(h) = &self.handle {
            h.send(cmd);
        }
    }

    /// Build a lock-free resize callback sharing a single `last_render_size` across theater and
    /// carousel card views so expanding after docking always restores full resolution.
    pub fn resize_callback(&self) -> impl Fn(u32, u32) + 'static {
        let handle = self.handle.clone();
        let last = self.last_render_size.clone();
        move |w, h| {
            if let Ok(mut guard) = last.lock() {
                if *guard == (w, h) {
                    return;
                }
                *guard = (w, h);
            }
            if let Some(h_ref) = &handle {
                h_ref.send(EmbeddedCommand::SetRenderSize {
                    width: w,
                    height: h,
                });
            }
        }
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
    /// Falls back cleanly to external mpv if `libmpv` cannot be loaded.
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
                tracing::warn!("Built-in player unavailable, falling back to external mpv: {err}");
                let label = self.display_title(id);
                self.open_in_mpv(path, start, label, cx);
                return;
            }
        };
        // One player at a time: quit external mpv if it currently has a file open.
        if !self.builtin.active && self.now.media.is_some() {
            self.now.stopping = true;
            self.player_command(seiton_player::PlayerCommand::Quit);
        }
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
        self.builtin.pending_stream = None;
        self.builtin.theater = !self.builtin.keep_docked;
        self.builtin.buffering = false;
        self.builtin.loading = true;
        self.builtin.surface.clear(cx);
        if let Ok(mut last) = self.builtin.last_render_size.lock() {
            *last = (0, 0);
        }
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
        self.navigate(Page::NowPlaying, cx);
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
                    let stopped = matches!(pe, PlayerEvent::Stopped(_));
                    if matches!(pe, PlayerEvent::MediaChanged { .. }) {
                        self.builtin.loading = false;
                    }
                    self.on_player_event(pe, cx);
                    // Tear down built-in ownership if playback stopped with no replacement load
                    // pending so external mpv is never ignored indefinitely.
                    if stopped
                        && self.now.started.is_none()
                        && self.builtin.pending_stream.is_none()
                        && self.builtin.active
                    {
                        self.builtin.active = false;
                        self.builtin.theater = false;
                        self.builtin.keep_docked = false;
                        self.builtin.buffering = false;
                        self.stop_active_stream();
                        self.builtin.surface.clear(cx);
                        cx.notify();
                    }
                }
            }
            EmbeddedEvent::FrameReady(_) => {
                if !self.builtin.active || self.builtin.loading {
                    return;
                }
                // Empty when an earlier event already took this newer frame.
                if let Some(frame) = frame_source.take() {
                    let bytes = std::sync::Arc::unwrap_or_clone(frame.bytes);
                    if self
                        .builtin
                        .surface
                        .update(frame.width, frame.height, bytes, frame.seq, cx)
                    {
                        cx.emit(VideoFrameTick);
                    }
                }
            }
            EmbeddedEvent::Buffering(buffering) => {
                if self.builtin.buffering != buffering {
                    self.builtin.buffering = buffering;
                    cx.notify();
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
                if self.now.started.is_none() && self.builtin.pending_stream.is_none() {
                    self.builtin.active = false;
                    self.builtin.theater = false;
                    self.builtin.keep_docked = false;
                    self.builtin.buffering = false;
                    self.stop_active_stream();
                    self.builtin.surface.clear(cx);
                }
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

    pub fn builtin_set_volume(&mut self, volume: f64, persist: bool, cx: &mut Context<Self>) {
        let vol = volume.clamp(0.0, 150.0);
        self.builtin.volume = vol;
        self.settings.mpv.volume = vol.round() as u8;
        if persist {
            self.save_settings();
        }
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

    /// Open a downloading episode via the built-in torrent client's local HTTP Range stream
    /// (#398, #399, #401, #412). Uses the built-in player when enabled, else external mpv.
    pub(crate) fn play_downloading_episode(
        &mut self,
        id: AnimeId,
        episode: u32,
        dl: DownloadingFile,
        start: Option<f64>,
        cx: &mut Context<Self>,
    ) {
        let play_epoch = if self.uses_builtin_player() {
            self.await_stream(id, episode, PendingStep::Connecting, cx)
        } else {
            self.stop_active_stream();
            self.builtin.playback_epoch += 1;
            self.builtin.playback_epoch
        };
        let torrents = self.services.torrents.clone();
        let hash = dl.hash.clone();
        let file_index = dl.file_index;
        let open =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { torrents.open_stream(&hash, file_index).await },
            );
        cx.spawn(async move |this, cx| match open.await {
            Ok(Ok(stream_handle)) => {
                let _ = this.update(cx, |s, cx| {
                    // Drop the newly opened stream immediately if the user stopped or started
                    // something else while `open_stream` was awaiting.
                    if s.builtin.playback_epoch != play_epoch {
                        stream_handle.stop();
                        return;
                    }
                    let url = stream_handle.url().to_string();
                    let stats = stream_handle.stats();
                    let duration_est = s
                        .row(id)
                        .and_then(|r| r.anime.duration)
                        .map(|m| f64::from(m) * 60.0);
                    s.builtin.stream_epoch += 1;
                    let epoch = s.builtin.stream_epoch;
                    s.builtin.stream = Some(ActiveStream {
                        handle: stream_handle,
                        hash: dl.hash.clone(),
                        anime_id: id,
                        episode,
                        stats,
                        health: StreamHealthTracker::new(dl.file_size, duration_est),
                        too_slow: None,
                        stalled: false,
                        still: Still::default(),
                        epoch,
                    });
                    s.now.stream_id = Some(StreamIdentity {
                        url: url.clone(),
                        anime_id: id,
                        episode,
                        file_size: dl.file_size,
                    });
                    s.poll_active_stream(epoch, cx);
                    if s.uses_builtin_player() {
                        s.open_in_builtin(id, PathBuf::from(&url), start, cx);
                    } else {
                        let label = format!("{} \u{b7} Ep {episode}", s.display_title(id));
                        s.open_in_mpv(PathBuf::from(&url), start, label, cx);
                    }
                    cx.notify();
                });
            }
            Ok(Err(e)) => {
                let _ = this.update(cx, |s, cx| {
                    if s.builtin.playback_epoch == play_epoch {
                        s.give_up_stream(cx);
                        s.flash(format!("Could not stream episode: {e}"), true);
                        cx.notify();
                    }
                });
            }
            Err(_) => {}
        })
        .detach();
    }

    /// Refresh stream progress, downloaded piece segments and slow-stream health once a second
    /// while streaming (#401, #412). Stops automatically as soon as the stream ends or finishes.
    fn poll_active_stream(&mut self, epoch: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep_going = this.update(cx, |s, cx| {
                    let has_frame = s.builtin.surface.frame().is_some();
                    let paused_for_cache = s.builtin.buffering;
                    let paused = s.now.paused;
                    let builtin = s.builtin.active;
                    let at = s.now.position.map(|(at, _)| at);
                    let plays = !paused && !s.now.at_end;
                    let Some(st) = s.builtin.stream.as_mut() else {
                        return false;
                    };
                    if st.epoch != epoch {
                        return false;
                    }
                    st.stats = st.handle.stats();
                    st.stalled = st.still.look(at, plays) && !st.stats.finished;
                    let buffering = !st.stats.finished
                        && (st.stalled
                            || if builtin {
                                paused_for_cache || (!has_frame && !paused)
                            } else {
                                !paused && st.stats.downloaded_bytes == 0
                            });
                    st.too_slow = match st.health.update(
                        Instant::now(),
                        st.stats.speed_bps,
                        st.stats.live_peers,
                        st.stats.finished,
                        buffering,
                    ) {
                        StreamHealth::Ok => None,
                        StreamHealth::TooSlow(reason) => Some(reason),
                    };
                    if buffering {
                        // Paused on the Torrents page: watching it needs the rest after all.
                        s.services.torrents.resume_stream(&st.hash);
                    }
                    let done = st.stats.finished;
                    cx.notify();
                    !done
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// #415: fetch the first half of the next episode while this one plays, when the user turned
    /// that on. Called each second of the video; [`decide_preload`] says what to do.
    pub(crate) fn follow_preload(&mut self, cx: &mut Context<Self>) {
        if !self.settings.mpv.preload_next || self.now.paused {
            return;
        }
        let Some((id, n)) = (self.now.recognized.as_ref())
            .filter(|r| r.number > 0)
            .map(|r| (r.anime_id, r.number + 1))
        else {
            return;
        };
        let Some((position_secs, duration_secs)) = self.now.position else {
            return;
        };
        let asked = (self.builtin.next_preload.as_ref())
            .filter(|p| p.episode == (id, n) && p.asked.elapsed() < ASK_PRELOAD_AGAIN);
        let was_paused = asked.is_some_and(|p| p.paused);
        // Without a stream the episode is on disk.
        let stats = self.builtin.stream.as_ref().map(|st| &st.stats);
        let action = decide_preload(&PreloadInput {
            enabled: true,
            automatic_handles_it: self.torrent.is_followed(id, n, n),
            next_on_disk: false,
            next_aired: self.can_stream(id, n),
            position_secs,
            duration_secs,
            current_complete: stats.is_none_or(|s| s.finished),
            buffer_ahead_secs: stats.map_or(0.0, |s| {
                buffer_ahead_secs(&s.segments, position_secs, duration_secs)
            }),
            download_bps: stats.map_or(0, |s| s.speed_bps),
            playback_bps: stats.map_or(0, |s| (s.total_bytes as f64 / duration_secs) as u64),
            currently_preloading: asked.is_some(),
        });
        let torrents = self.services.torrents.clone();
        let pause = match action {
            PreloadAction::Idle => return,
            PreloadAction::Start => {
                self.builtin.next_preload = Some(NextPreload {
                    episode: (id, n),
                    asked: Instant::now(),
                    paused: false,
                });
                gpui_tokio::Tokio::spawn(cx, async move {
                    if let Err(e) = torrents.preload_episode(id, n).await {
                        tracing::debug!("no preload of episode {n}: {e}");
                    }
                })
                .detach();
                return;
            }
            PreloadAction::Continue => false,
            PreloadAction::Pause => true,
        };
        // Again while it waits: the release may only be found by now.
        if pause || was_paused {
            if let Some(p) = &mut self.builtin.next_preload {
                p.paused = pause;
            }
            torrents.pause_preload(id, n, pause);
        }
    }

    /// #400: Play an episode that is not downloaded yet — search for releases, auto-start on one
    /// clear best pick, ask the user when ambiguous (saving their choice as the anime's group
    /// preference), or ask for a torrent site once when none is configured.
    pub fn stream_undownloaded_episode(
        &mut self,
        id: AnimeId,
        episode: u32,
        start: Option<f64>,
        cx: &mut Context<Self>,
    ) {
        let play_epoch = if self.uses_builtin_player() {
            self.await_stream(id, episode, PendingStep::Searching, cx)
        } else {
            self.builtin.playback_epoch += 1;
            self.builtin.playback_epoch
        };
        let torrents = self.services.torrents.clone();
        let search = gpui_tokio::Tokio::spawn(cx, async move {
            torrents.search_and_start_stream(id, episode).await
        });
        cx.spawn(async move |this, cx| match search.await {
            Ok(Ok(seiton_torrent::StreamSearchOutcome::NoProvider)) => {
                let _ = this.update(cx, |s, cx| {
                    if s.builtin.playback_epoch == play_epoch {
                        s.give_up_stream(cx);
                        cx.emit(crate::episode_downloads::StreamNeedsProvider {
                            id,
                            episode,
                            start,
                        });
                    }
                });
            }
            Ok(Ok(seiton_torrent::StreamSearchOutcome::Started(preview))) => {
                let _ = this.update(cx, |s, cx| {
                    if s.builtin.playback_epoch != play_epoch {
                        return;
                    }
                    let expected_hash =
                        crate::episode_downloads::provider_torrent_hash(&preview.torrent);
                    s.torrent.downloads = s.services.torrents.downloads();
                    s.torrent.version += 1;
                    s.wait_and_stream_episode(
                        id,
                        episode,
                        preview.torrent.name,
                        expected_hash,
                        start,
                        cx,
                    );
                });
            }
            Ok(Ok(
                seiton_torrent::StreamSearchOutcome::Choose(_)
                | seiton_torrent::StreamSearchOutcome::NotFound,
            )) => {
                let _ = this.update(cx, |s, cx| {
                    if s.builtin.playback_epoch == play_epoch {
                        // Still there when the user closes the releases without a choice.
                        if let Some(p) = &mut s.builtin.pending_stream {
                            p.step = PendingStep::Pick;
                            cx.notify();
                        }
                        cx.emit(crate::episode_downloads::ReleaseNotFound {
                            id,
                            episode,
                            last: None,
                            play_on_pick: true,
                        });
                    }
                });
            }
            Ok(Err(e)) => {
                let _ = this.update(cx, |s, cx| {
                    if s.builtin.playback_epoch == play_epoch {
                        s.give_up_stream(cx);
                        s.flash(e, true);
                        cx.notify();
                    }
                });
            }
            Err(_) => {}
        })
        .detach();
    }

    /// Episode `episode` of `id` is to play and has nothing to show yet: what played before it
    /// stops now, and Now Playing says how far this one is. The epoch it is in.
    fn await_stream(
        &mut self,
        id: AnimeId,
        episode: u32,
        step: PendingStep,
        cx: &mut Context<Self>,
    ) -> u64 {
        let known =
            (self.builtin.pending_stream).is_some_and(|p| (p.anime_id, p.episode) == (id, episode));
        self.stop_active_stream();
        self.builtin.playback_epoch += 1;
        if self.uses_builtin_player() {
            self.end_playback(cx);
        }
        self.builtin.pending_stream = Some(PendingStream {
            anime_id: id,
            episode,
            step,
        });
        let anime = self.anime(id).cloned();
        self.now.recognized = Some(crate::playing::Recognized {
            anime_id: id,
            title: (anime.as_ref())
                .map(|a| self.title_of(a))
                .unwrap_or_else(|| format!("#{id}").into()),
            number: episode,
            total: anime.as_ref().and_then(|a| a.total_episodes()),
        });
        // Only the first time: the user may be on another page by now.
        if self.uses_builtin_player() && !known {
            self.builtin.theater = !self.builtin.keep_docked;
            self.navigate(Page::NowPlaying, cx);
        }
        cx.notify();
        self.builtin.playback_epoch
    }

    /// The episode of [`Self::await_stream`] will not play.
    fn give_up_stream(&mut self, cx: &mut Context<Self>) {
        if self.builtin.pending_stream.is_some() {
            self.stop_builtin_player(cx);
        }
    }

    /// Close what plays because another episode takes its place, before that one can be opened.
    fn end_playback(&mut self, cx: &mut Context<Self>) {
        if self.builtin.active {
            self.save_position(true);
            self.builtin.send(EmbeddedCommand::Stop);
        } else if self.now.media.is_some() {
            self.save_position(true);
            self.now.stopping = true;
            self.player_command(seiton_player::PlayerCommand::Quit);
        }
        self.builtin.active = false;
        self.builtin.buffering = false;
        self.builtin.surface.clear(cx);
        self.builtin.tracks.clear();
        self.builtin.chapters.clear();
        self.forget_playback(cx);
    }

    /// Wait briefly for a freshly queued torrent to register in the built-in client, showing the
    /// buffering state in `Page::NowPlaying` right away, then start the HTTP Range stream (#400, #412).
    pub fn wait_and_stream_episode(
        &mut self,
        id: AnimeId,
        episode: u32,
        _release_name: String,
        expected_hash: Option<String>,
        start: Option<f64>,
        cx: &mut Context<Self>,
    ) {
        let play_epoch = self.await_stream(id, episode, PendingStep::Connecting, cx);
        cx.spawn(async move |this, cx| {
            for _ in 0..120 {
                let state = this.update(cx, |s, cx| {
                    if s.builtin.playback_epoch != play_epoch {
                        return None;
                    }
                    s.builtin.pending_stream.as_ref()?;
                    if let Some(dl) = s.services.torrents.downloading_episode(id, episode)
                        && expected_hash
                            .as_deref()
                            .is_none_or(|h| dl.hash.eq_ignore_ascii_case(h))
                    {
                        s.play_downloading_episode(id, episode, dl, start, cx);
                        return Some(true);
                    }
                    Some(false)
                });
                match state {
                    Ok(Some(true)) | Ok(None) | Err(_) => return,
                    Ok(Some(false)) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(250))
                            .await;
                    }
                }
            }
            let _ = this.update(cx, |s, cx| {
                if s.builtin.playback_epoch == play_epoch && s.builtin.pending_stream.is_some() {
                    s.stop_builtin_player(cx);
                    s.flash("Could not start stream", true);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn stop_active_stream(&mut self) {
        self.builtin.pending_stream = None;
        if let Some(st) = self.builtin.stream.take() {
            st.handle.stop();
        }
        self.now.stream_id = None;
    }

    /// #401, #412: "Try another release" / "Change" — open the release picker in stream mode.
    pub fn stream_try_another_release(&mut self, cx: &mut Context<Self>) {
        let target = self
            .builtin
            .stream
            .as_ref()
            .map(|st| (st.anime_id, st.episode))
            .or_else(|| {
                self.builtin
                    .pending_stream
                    .as_ref()
                    .map(|p| (p.anime_id, p.episode))
            })
            .or_else(|| self.now.recognized.as_ref().map(|r| (r.anime_id, r.number)));
        if let Some((id, episode)) = target {
            if self.builtin.active && !self.now.paused {
                self.set_paused(true);
            }
            cx.emit(crate::episode_downloads::ReleaseNotFound {
                id,
                episode,
                last: None,
                play_on_pick: true,
            });
        }
        cx.notify();
    }

    /// The user makes the player full screen, or puts it back in its card on Now Playing.
    pub fn set_player_fullscreen(&mut self, full: bool, cx: &mut Context<Self>) {
        self.builtin.keep_docked = !full;
        self.show_player_fullscreen(full, cx);
    }

    /// Back in the card without the user asking for it: the ending starts, or another page opens.
    pub fn dock_player(&mut self, cx: &mut Context<Self>) {
        self.show_player_fullscreen(false, cx);
    }

    fn show_player_fullscreen(&mut self, full: bool, cx: &mut Context<Self>) {
        let full = full && self.builtin.is_on();
        if self.builtin.theater != full {
            self.builtin.theater = full;
            cx.notify();
        }
    }

    /// Stop watching in the built-in player (`Q`, #408): save position, stop libmpv,
    /// release the video frame, close any stream (leaving download running) and return.
    pub fn stop_builtin_player(&mut self, cx: &mut Context<Self>) {
        self.builtin.playback_epoch += 1;
        // A stream that never opened has no session to end: only its name was shown.
        if self.builtin.pending_stream.is_some() && self.now.media.is_none() {
            self.now.recognized = None;
        }
        self.stop_active_stream();
        self.builtin.theater = false;
        self.builtin.keep_docked = false;
        self.builtin.buffering = false;
        if self.builtin.active {
            self.save_position(true);
            self.now.stopping = true;
            self.builtin.active = false;
            self.builtin.send(EmbeddedCommand::Stop);
            self.builtin.surface.clear(cx);
            self.builtin.tracks.clear();
            self.builtin.chapters.clear();
        }
        if self.page() == Page::NowPlaying {
            self.leave_now_playing(cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_video_that_stands_still_waits() {
        let mut still = Still::default();
        let mut look = |at, plays| still.look(Some(at), plays);
        assert!(!look(1.0, true) && !look(2.0, true));
        // The first look can come just before the next position.
        assert!(!look(2.0, true));
        assert!(look(2.0, true) && look(2.0, true));
        assert!(!look(3.0, true));
        // Paused by the user, for as long as they like.
        assert!(!look(3.0, false) && !look(3.0, false) && !look(3.0, false));
        assert!(!look(3.0, true));
    }
}
