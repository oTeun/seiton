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
    pub anime_id: AnimeId,
    pub episode: u32,
    pub release_name: String,
    pub stats: StreamStats,
    pub health: StreamHealthTracker,
    pub too_slow: Option<SlowReason>,
    epoch: u64,
}

/// Newly queued download waiting for the built-in client to register its metadata so streaming
/// can begin immediately (#400, #412).
pub struct PendingStream {
    pub anime_id: AnimeId,
    pub episode: u32,
    pub release_name: String,
    epoch: u64,
}

/// Runtime state of the built-in libmpv player stored on [`AppState`].
pub struct BuiltinPlayer {
    /// Lazily spawned libmpv engine handle.
    handle: Option<EmbeddedHandle>,
    /// True while the built-in player owns active playback (external mpv events are ignored, #406).
    pub active: bool,
    /// True when the built-in player is expanded full-window inside `Page::NowPlaying` (theater
    /// mode); false when docked inside the Now Playing carousel card.
    pub theater: bool,
    /// Active local HTTP Range stream when playing a downloading episode (#399, #412).
    pub stream: Option<ActiveStream>,
    /// Freshly queued release waiting for torrent metadata before streaming starts (#400, #412).
    pub pending_stream: Option<PendingStream>,
    stream_epoch: u64,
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
    /// `(anime_id, next_episode)` already checked for background preloading (#415).
    preload_attempted: Option<(AnimeId, u32)>,
}

impl Default for BuiltinPlayer {
    fn default() -> Self {
        Self {
            handle: None,
            active: false,
            theater: false,
            stream: None,
            pending_stream: None,
            stream_epoch: 0,
            surface: VideoSurface::new(),
            tracks: Vec::new(),
            chapters: Vec::new(),
            volume: 100.0,
            muted: false,
            video_size: None,
            track_prefs: BTreeMap::new(),
            prefs_loaded: false,
            preload_attempted: None,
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
        self.builtin.theater = true;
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
        self.stop_active_stream();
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
                        anime_id: id,
                        episode,
                        release_name: dl.release_name.clone(),
                        stats,
                        health: StreamHealthTracker::new(dl.file_size, duration_est),
                        too_slow: None,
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
                    s.flash(format!("Could not stream episode: {e}"), true);
                    cx.notify();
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
                    let paused = s.now.paused;
                    let Some(st) = s.builtin.stream.as_mut() else {
                        return false;
                    };
                    if st.epoch != epoch {
                        return false;
                    }
                    st.stats = st.handle.stats();
                    let buffering = !st.stats.finished && (!has_frame && !paused);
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

    /// Stop the local HTTP stream server while leaving the torrent download running (#398, #412).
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
        let torrents = self.services.torrents.clone();
        let search = gpui_tokio::Tokio::spawn(cx, async move {
            torrents.search_and_start_stream(id, episode).await
        });
        cx.spawn(async move |this, cx| match search.await {
            Ok(Ok(seiton_torrent::StreamSearchOutcome::NoProvider)) => {
                let _ = this.update(cx, |_, cx| {
                    cx.emit(crate::episode_downloads::StreamNeedsProvider { id, episode, start });
                });
            }
            Ok(Ok(seiton_torrent::StreamSearchOutcome::Started(preview))) => {
                let _ = this.update(cx, |s, cx| {
                    s.torrent.downloads = s.services.torrents.downloads();
                    s.torrent.version += 1;
                    s.wait_and_stream_episode(id, episode, preview.torrent.name, start, cx);
                });
            }
            Ok(Ok(
                seiton_torrent::StreamSearchOutcome::Choose(_)
                | seiton_torrent::StreamSearchOutcome::NotFound,
            )) => {
                let _ = this.update(cx, |_, cx| {
                    cx.emit(crate::episode_downloads::ReleaseNotFound {
                        id,
                        episode,
                        last: None,
                        play_on_pick: true,
                    });
                });
            }
            Ok(Err(e)) => {
                let _ = this.update(cx, |s, cx| {
                    s.flash(e, true);
                    cx.notify();
                });
            }
            Err(_) => {}
        })
        .detach();
    }

    /// Wait briefly for a freshly queued torrent to register in the built-in client, showing the
    /// buffering state in `Page::Player` right away, then start the HTTP Range stream (#400, #412).
    pub fn wait_and_stream_episode(
        &mut self,
        id: AnimeId,
        episode: u32,
        release_name: String,
        start: Option<f64>,
        cx: &mut Context<Self>,
    ) {
        self.stop_active_stream();
        self.builtin.stream_epoch += 1;
        let epoch = self.builtin.stream_epoch;
        self.builtin.pending_stream = Some(PendingStream {
            anime_id: id,
            episode,
            release_name,
            epoch,
        });
        if self.uses_builtin_player() {
            self.builtin.theater = true;
            self.builtin.surface.clear(cx);
            self.navigate(Page::NowPlaying, cx);
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            for _ in 0..120 {
                let state = this.update(cx, |s, cx| {
                    let pending = s.builtin.pending_stream.as_ref()?;
                    if pending.epoch != epoch {
                        return None;
                    }
                    if let Some(dl) = s.services.torrents.downloading_episode(id, episode) {
                        s.builtin.pending_stream = None;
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
                if s.builtin
                    .pending_stream
                    .as_ref()
                    .is_some_and(|p| p.epoch == epoch)
                {
                    s.builtin.pending_stream = None;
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

    /// #401: "Notify me when ready" — stop streaming, leave the download running in the background.
    pub fn stream_notify_when_ready(&mut self, cx: &mut Context<Self>) {
        self.stop_builtin_player(cx);
        self.flash("Notifying when ready", false);
        cx.notify();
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
            cx.emit(crate::episode_downloads::ReleaseNotFound {
                id,
                episode,
                last: None,
                play_on_pick: true,
            });
        }
        cx.notify();
    }

    /// Evaluate next-episode preloading after midpoint when buffer is healthy (#415).
    /// Only triggers with a clear release pick; never asks the user.
    pub(crate) fn maybe_preload_next(&mut self, cx: &mut Context<Self>) {
        if !cfg!(feature = "stream-playback")
            || !self.settings.mpv.preload_next
            || self.connectivity == seiton_sync::Connectivity::Offline
        {
            return;
        }
        let Some(rec) = self.now.recognized.as_ref() else {
            return;
        };
        let (pos, dur) = match self.now.position {
            Some((p, d)) if d > 0.0 => (p, d),
            _ => return,
        };
        if rec.number == 0 || rec.total.is_some_and(|t| rec.number >= t) {
            return;
        }
        let next_ep = rec.number + 1;
        let id = rec.anime_id;
        if self.builtin.preload_attempted == Some((id, next_ep)) {
            return;
        }
        let next_on_disk = self
            .library()
            .is_some_and(|l| l.find_episode(id, next_ep).is_some())
            || self
                .services
                .torrents
                .downloading_episode(id, next_ep)
                .is_some();
        let next_aired = self.anime(id).is_none_or(|a| {
            !matches!(
                seiton_core::episodes::airing(a, next_ep, None, Self::today()),
                seiton_core::episodes::Airing::Upcoming { .. }
            )
        });
        let automatic_handles_it = self.torrent.settings.automatic.enabled
            && self.torrent.shows.get(&id).is_none_or(|s| s.downloads);
        let (current_complete, buffer_ahead_secs, download_bps, playback_bps) =
            match self.builtin.stream.as_ref() {
                None => (true, dur, 0, 0),
                Some(st) => (
                    st.stats.finished,
                    seiton_torrent::preload::buffer_ahead_secs(&st.stats.segments, pos, dur),
                    st.stats.speed_bps,
                    st.health.needed_bps(),
                ),
            };
        let action =
            seiton_torrent::preload::decide_preload(&seiton_torrent::preload::PreloadInput {
                enabled: self.settings.mpv.preload_next,
                automatic_handles_it,
                next_on_disk,
                next_aired,
                position_secs: pos,
                duration_secs: dur,
                current_complete,
                buffer_ahead_secs,
                download_bps,
                playback_bps,
                currently_preloading: false,
            });
        if action != seiton_torrent::preload::PreloadAction::Start {
            return;
        }
        self.builtin.preload_attempted = Some((id, next_ep));
        let torrents = self.services.torrents.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move {
            torrents.preload_clear_release(id, next_ep).await
        });
        cx.spawn(async move |this, cx| {
            if let Ok(true) = task.await {
                let _ = this.update(cx, |s, cx| {
                    s.torrent.downloads = s.services.torrents.downloads();
                    s.torrent.version += 1;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Expand or dock the built-in player inside `Page::NowPlaying` (theater <-> carousel card).
    pub fn set_builtin_theater(&mut self, expanded: bool, cx: &mut Context<Self>) {
        let next = expanded && (self.builtin.active || self.builtin.pending_stream.is_some());
        if self.builtin.theater != next {
            self.builtin.theater = next;
            cx.notify();
        }
    }

    /// Stop watching in the built-in player (`Q`, #408): save position, stop libmpv,
    /// release the video frame, close any stream (leaving download running) and return.
    pub fn stop_builtin_player(&mut self, cx: &mut Context<Self>) {
        self.stop_active_stream();
        self.builtin.theater = false;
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
