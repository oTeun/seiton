//! Now playing (M4): mpv events -> recognition -> update session -> list edits, plus the
//! library index (play next, open folder). Methods on `AppState`; the bar is in `nowbar.rs`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Context, SharedString};
use seiton_core::AnimeId;
use seiton_library::{Known, StoreEpisodeData};
use seiton_matching::{
    FileKind, MatchMedia, MediaContainer, NotIdentified, candidate_ids, identify, identify_as,
    identify_known, normalize_path,
};
use seiton_player::countdown::{self, FOCUS_GRACE};
use seiton_player::resume::{ResumeTracker, Save};
use seiton_player::{
    AheadPolicy, Around, Countdown, Decision, DenyReason, NowPlayingSession, Output, Phase,
    PlayerCommand, PlayerEvent, PlayingEpisode, SessionConfig, Stop, WatchConfig, decide,
    goes_back,
};
use seiton_store::settings::EpisodeAhead;

use crate::nav::Page;
use crate::state::{AppState, OrLog, Undo, UndoKind};

/// How long "Updated to episode N" with Undo stays after the player closed.
const CLOSED_UPDATE_SHOWN: Duration = Duration::from_secs(30);
/// How long a player takes to close its file. Windows does not delete one that is open.
pub(crate) const FILE_CLOSES: Duration = Duration::from_millis(500);

/// A playback clock tick. Only the Shell (now playing bar) and NowPlayingPage
/// show live playback progress, so they subscribe to this instead of notifying every `AppState` observer.
#[derive(Clone, Copy, Debug)]
pub struct PlaybackTick;

impl gpui::EventEmitter<PlaybackTick> for AppState {}

/// What is playing, as shown in the now-playing bar.
#[derive(Clone, Debug)]
pub struct Recognized {
    pub anime_id: AnimeId,
    pub title: SharedString,
    pub number: u32,
    pub total: Option<u32>,
}

/// Identity of a local HTTP stream started by Seiton so Now Playing, 85% updates and resume
/// positions follow the anime & episode rather than parsing `http://127.0.0.1:...` (#399).
#[derive(Clone, Debug)]
pub struct StreamIdentity {
    pub url: String,
    pub anime_id: AnimeId,
    pub episode: u32,
    pub file_size: u64,
}

/// Playback state (NP-01..09).
pub struct NowPlaying {
    pub session: NowPlayingSession,
    pub recognized: Option<Recognized>,
    /// Title of media that was not recognized (manual match, MEDIA-04).
    pub unrecognized: Option<SharedString>,
    /// Raw media of the current playback (for manual match); `None` once mpv closed it.
    pub media: Option<(Option<String>, Option<String>)>,
    /// What mpv has open, also while detection is off and `media` is empty (#431).
    open: Option<(Option<String>, Option<String>)>,
    /// Whether the open file is a main episode: an opening or special updates nothing.
    main_episode: bool,
    /// The episode that was watched and closed last.
    closed: Option<Watched>,
    /// The open file stands at its end (mpv's `keep-open`).
    pub(crate) at_end: bool,
    /// Seiton asked mpv to close the open file: its viewer stops watching.
    pub(crate) stopping: bool,
    /// Starts the next episode by itself once this one is over.
    pub countdown: Countdown,
    /// Playback position and duration in seconds, once mpv reports both.
    pub position: Option<(f64, f64)>,
    pub paused: bool,
    pub connected: bool,
    /// Snapshot for undoing the automatic/confirmed update of the current episode.
    pub commit_undo: Option<Undo>,
    /// Counts player closes, so the expiry timer of one leaves later sessions alone.
    close_generation: u64,
    /// The file Seiton started last, until mpv has it open.
    pub(crate) started: Option<PathBuf>,
    /// Active local HTTP stream identity started by Seiton (#399).
    pub(crate) stream_id: Option<StreamIdentity>,
    /// The single episode playing from a file, whose position is saved for resuming (#146).
    resume: Option<ResumeTrack>,
}

/// An episode that was watched up to the update point, or updated in the list: the Now Playing
/// page stays with it, and goes on to the next one (NP-01).
#[derive(Clone, Debug)]
pub struct Watched {
    pub recognized: Recognized,
    /// The episodes in the file.
    pub numbers: Vec<u32>,
}

/// Where the position of the playing episode is saved.
#[derive(Clone, Copy, Debug)]
struct ResumeTrack {
    anime_id: AnimeId,
    episode: u32,
    file_size: u64,
    tracker: ResumeTracker,
}

impl Default for NowPlaying {
    fn default() -> Self {
        NowPlaying {
            session: NowPlayingSession::new(SessionConfig::default()),
            recognized: None,
            unrecognized: None,
            media: None,
            open: None,
            main_episode: false,
            closed: None,
            at_end: false,
            stopping: false,
            countdown: Countdown::default(),
            position: None,
            paused: false,
            connected: false,
            commit_undo: None,
            close_generation: 0,
            started: None,
            stream_id: None,
            resume: None,
        }
    }
}

impl NowPlaying {
    pub fn phase(&self) -> Phase {
        self.session.phase()
    }

    /// Whether Now Playing has anything to show (active playback, a due skip-ahead
    /// question, an undoable commit, or unrecognized media).
    pub fn is_active(&self) -> bool {
        self.recognized.is_some() || self.unrecognized.is_some()
    }

    /// The open episode, when it was watched.
    fn watched(&self) -> Option<Watched> {
        let percent = self.session.config().percent;
        let watched = countdown::watched(self.phase(), percent, self.position);
        Some(Watched {
            recognized: self.playing().filter(|_| watched)?.clone(),
            numbers: self.session.episode()?.numbers.clone(),
        })
    }

    /// The watched episode that closed last, or that stands at its end.
    pub fn finished(&self) -> Option<Watched> {
        if self.at_end {
            self.watched()
        } else {
            self.closed.clone()
        }
    }

    /// The recognized episode while mpv still has it open. `recognized` outlives the file
    /// when the session is kept after closing (undoable update, confirmation due), so "playing"
    /// labels must use this (#120).
    pub fn playing(&self) -> Option<&Recognized> {
        self.recognized.as_ref().filter(|_| self.media.is_some())
    }

    /// Whether mpv has episode `n` of `id` open; a batch file holds several.
    pub fn is_playing(&self, id: AnimeId, n: u32) -> bool {
        self.playing().is_some_and(|r| r.anime_id == id)
            && self
                .session
                .episode()
                .is_some_and(|e| e.numbers.contains(&n) || e.watched_number() == Some(n))
    }

    /// Whether Seiton started the file at `path`; true once per start.
    fn take_started(&mut self, path: Option<&str>) -> bool {
        let same =
            |a: &std::path::Path, b| normalize_path(&a.to_string_lossy()) == normalize_path(b);
        self.started
            .take_if(|s| path.is_some_and(|p| same(s, p)))
            .is_some()
    }

    /// Clear a finished post-close session (undo clicked, confirmation cancelled, or undo
    /// superseded by a newer edit). `closed` stays.
    pub(crate) fn clear_finished(&mut self) {
        self.session.clear();
        self.recognized = None;
        self.unrecognized = None;
        self.commit_undo = None;
        self.position = None;
        self.paused = false;
        self.resume = None;
    }

    /// The media closed: end the session and forget the file, keeping `recognized` only while
    /// a due skip-ahead confirmation or an undoable commit still needs attention.
    fn close(&mut self) -> Vec<Output> {
        // mpv reports a close twice (the file, then itself): the second has nothing to keep.
        if self.media.is_some() {
            self.closed = self.watched();
        }
        let out = self.session.media_closed();
        let keep = matches!(self.session.phase(), Phase::Confirming { due: true })
            || (matches!(self.session.phase(), Phase::Committed) && self.commit_undo.is_some());
        if !keep {
            self.session.clear();
            self.recognized = None;
            self.commit_undo = None;
        }
        self.unrecognized = None;
        self.media = None;
        self.at_end = false;
        self.position = None;
        self.paused = false;
        self.resume = None;
        self.close_generation += 1;
        out
    }

    /// Take up the episode that closed last again, to mark it watched after all.
    fn reopen_closed(&mut self) {
        let Some(done) = self.closed.clone() else {
            return;
        };
        if self.media.is_none() && self.session.episode().is_none() {
            let episode = PlayingEpisode {
                anime_id: done.recognized.anime_id,
                numbers: done.numbers,
                total: done.recognized.total,
                outside_library: false,
            };
            self.session.start(episode, Decision::Allow);
            self.recognized = Some(done.recognized);
            // The timer of an update undone before this one is not this one's.
            self.close_generation += 1;
        }
    }

    /// An update shown after the player closed, which goes away by itself.
    fn shows_closed_update(&self) -> bool {
        self.media.is_none() && matches!(self.phase(), Phase::Committed)
    }

    /// Clear the update left by close `generation`; false when something newer took its place.
    fn expire_closed_update(&mut self, generation: u64) -> bool {
        let expired = self.close_generation == generation && self.shows_closed_update();
        if expired {
            self.clear_finished();
        }
        expired
    }
}

/// The recognition candidates: list anime plus cached one-hop relations (MATCH-05), and the
/// user's synonyms (MATCH-11).
pub struct Recognition {
    pub container: Arc<MediaContainer>,
    pub data: Arc<StoreEpisodeData>,
    /// `Store::metadata_version` when `data` was read.
    version: u64,
}

impl Recognition {
    /// The recognition data for `version` of the cached metadata (#251). Most list edits change
    /// neither the cached anime and mappings nor the candidates (progress, score, notes), so
    /// `last` is handed back as it is; `load` (every cached anime and its mapping) runs only
    /// when the metadata moved, and the container is rebuilt only for other candidates.
    fn refreshed(
        last: Option<Arc<Recognition>>,
        version: u64,
        load: impl FnOnce() -> StoreEpisodeData,
        candidates: impl FnOnce(&StoreEpisodeData) -> Vec<MatchMedia>,
    ) -> Arc<Recognition> {
        let last = last.filter(|l| l.version == version);
        let data = match &last {
            Some(l) => l.data.clone(),
            None => Arc::new(load()),
        };
        let media = candidates(&data);
        // The candidate ids are unique, so the container holds exactly `media`.
        match last {
            Some(l) if l.container.media() == media.as_slice() => l,
            _ => Arc::new(Recognition {
                container: Arc::new(MediaContainer::new(media)),
                data,
                version,
            }),
        }
    }
}

impl AppState {
    fn session_config(&self) -> SessionConfig {
        SessionConfig {
            percent: self.settings.recognition.percent(),
        }
    }

    /// Recognition data, rebuilt after the list or caches change.
    pub fn recognition(&mut self) -> Arc<Recognition> {
        if let Some(r) = &self.recognition_cache {
            return r.clone();
        }
        let store = &self.services.store;
        // Read before the data: a write in between then only costs one more rebuild.
        let version = store.metadata_version();
        let r = Recognition::refreshed(
            self.recognition_last.take(),
            version,
            || StoreEpisodeData::load(store),
            |data| {
                let mut ids = candidate_ids(self.rows.iter().map(|r| &r.anime));
                // Not on the list: anime the user gave a title for (NP-12), and those the
                // library has files of, so removing one from the list keeps its files.
                let mut seen: HashSet<AnimeId> = ids.iter().copied().collect();
                let titled = self.user.iter().filter(|(_, u)| !u.synonyms.is_empty());
                let mut more: Vec<AnimeId> = titled.map(|(id, _)| *id).collect();
                if let Some(library) = self.library() {
                    more.extend(library.rows().iter().filter_map(|r| r.media_id));
                }
                more.retain(|id| seen.insert(*id));
                more.sort_unstable();
                ids.extend(more);
                let now = Self::now();
                ids.into_iter()
                    .filter_map(|id| data.anime(id).or_else(|| self.row(id).map(|r| &r.anime)))
                    .map(|a| MatchMedia::from_anime(a, self.user.get(&a.id), now))
                    .collect()
            },
        );
        self.recognition_last = Some(r.clone());
        self.recognition_cache = Some(r.clone());
        r
    }

    fn roots(&self) -> Vec<String> {
        self.settings
            .library
            .folders
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect()
    }

    // ---- player events --------------------------------------------------------------------

    pub fn on_player_event(&mut self, ev: PlayerEvent, cx: &mut Context<Self>) {
        // The file that made way for an episode that is still to come: `forget_playback` closed it.
        if matches!(ev, PlayerEvent::Stopped(_) | PlayerEvent::Disconnected)
            && self.builtin.pending_stream.is_some()
            && self.uses_builtin_player()
        {
            self.now.stopping = false;
            self.now.open = None;
            self.now.connected &= !matches!(ev, PlayerEvent::Disconnected);
            return;
        }
        match ev {
            PlayerEvent::Connected => self.now.connected = true,
            PlayerEvent::Disconnected => {
                self.now.connected = false;
                self.now.open = None;
                self.now.stopping = false;
                // mpv is gone while a file was open: it crashed, or was killed.
                if self.now.media.is_some() {
                    self.now.countdown.stop();
                }
                self.save_position(true);
                self.media_closed(cx);
            }
            PlayerEvent::MediaChanged { path, title } => {
                self.now.countdown.reset();
                self.now.at_end = false;
                self.now.stopping = false;
                self.save_position(true);
                self.now.resume = None;
                self.now.position = None;
                self.now.paused = false;
                self.now.open = Some((path.clone(), title.clone()));
                if self.settings.recognition.detection_enabled {
                    let started = self.now.take_started(path.as_deref());
                    self.now.media = Some((path.clone(), title.clone()));
                    self.recognize(path, title, cx);
                    // Files opened outside Seiton, and mpv moving on, leave the page alone.
                    if started && self.now.playing().is_some() {
                        self.navigate(Page::NowPlaying, cx);
                    }
                }
            }
            PlayerEvent::Position { time_pos, duration } => {
                let (before, phase) = (self.now.position, self.now.phase());
                self.now.position = Some((time_pos, duration));
                let saved = self.save_position(false);
                let out = self.now.session.position(time_pos, duration);
                let acted = !out.is_empty();
                self.handle_outputs(out, cx);
                if !same_clock(before, self.now.position) {
                    self.follow_preload(cx);
                }
                // #246: mpv reports the position many times a second. Draw only when something
                // shown changed; pure clock ticks notify only the Shell nowbar and NowPlayingPage.
                if !acted && !saved && phase == self.now.phase() {
                    if !same_clock(before, self.now.position) {
                        cx.emit(PlaybackTick);
                    }
                    return;
                }
            }
            PlayerEvent::Paused(p) => {
                if p {
                    self.save_position(true);
                }
                self.now.paused = p;
            }
            PlayerEvent::AtEnd(at_end) => {
                self.now.at_end = at_end;
                if at_end {
                    self.episode_over(Stop::End, self.now.watched().is_some(), cx);
                } else {
                    self.now.countdown.reset();
                }
            }
            PlayerEvent::Stopped(how) => {
                let watched = self.now.watched().is_some();
                let how = if std::mem::take(&mut self.now.stopping) {
                    Stop::Other
                } else {
                    how
                };
                self.now.open = None;
                self.save_position(true);
                // Seiton is putting another file in its place: that one takes over from here,
                // and the page does not close in between.
                if how == Stop::End || self.now.started.is_none() {
                    self.media_closed(cx);
                }
                self.episode_over(how, watched, cx);
            }
        }
        self.update_tray();
        cx.notify();
    }

    /// #146: save (or forget) where the playing episode is, throttled unless `force` (pause,
    /// close). Local state: no list edit, no sync. True when `positions` changed.
    pub(crate) fn save_position(&mut self, force: bool) -> bool {
        let (Some(t), Some((pos, duration))) = (self.now.resume.as_mut(), self.now.position) else {
            return false;
        };
        if !self.settings.mpv.resume {
            return false;
        }
        let key = (t.anime_id, t.episode);
        let store = &self.services.store;
        match t
            .tracker
            .update(pos, duration, force, self.settings.recognition.percent())
        {
            Save::Keep => false,
            Save::Write => {
                let p = seiton_store::EpisodePosition {
                    episode: t.episode,
                    position_secs: pos,
                    duration_secs: duration,
                    file_size: t.file_size,
                    updated_at: Self::now(),
                };
                store
                    .position_put(t.anime_id, &p)
                    .or_log("the resume position");
                self.positions.insert(key, p);
                true
            }
            Save::Forget => {
                store
                    .position_delete(t.anime_id, t.episode)
                    .or_log("the resume position");
                self.positions.remove(&key).is_some()
            }
        }
    }

    /// The resume setting was turned off: forget every saved position.
    pub fn clear_positions(&mut self) {
        self.services
            .store
            .positions_clear()
            .or_log("the resume positions");
        self.positions.clear();
    }

    /// The detection switch changed (#431): off ends the running session without an update, on
    /// recognizes the file that is open.
    pub(crate) fn detection_changed(&mut self, cx: &mut Context<Self>) {
        if !self.settings.recognition.detection_enabled {
            if self.now.media.take().is_some() {
                self.save_position(true);
                self.now.at_end = false;
                self.now.countdown.stop();
                self.now.clear_finished();
                self.leave_empty_now_playing(cx);
            }
        } else if self.now.media.is_none()
            && let Some((path, title)) = self.now.open.clone()
        {
            self.now.media = Some((path.clone(), title.clone()));
            self.recognize(path, title, cx);
        }
        self.update_tray();
        cx.notify();
    }

    /// NP-03: what the list says about updating to `ep`.
    fn decide_update(&self, ep: &PlayingEpisode) -> Decision {
        if !self.now.main_episode {
            // OP/ED/specials never update the list (DET-06).
            return Decision::Deny(DenyReason::InvalidEpisode);
        }
        let r = &self.settings.recognition;
        let ahead = match r.episode_ahead {
            EpisodeAhead::Allow => AheadPolicy::Allow,
            EpisodeAhead::Confirm => AheadPolicy::Confirm,
            EpisodeAhead::Ignore => AheadPolicy::Ignore,
        };
        let entry = self.row(ep.anime_id).map(|r| &r.entry);
        decide(ep, entry, r.ignore_outside_library, ahead)
    }

    /// The list changed: decide again about the episode that is playing (#431).
    pub(crate) fn redecide_playing(&mut self) {
        if let Some(ep) = self.now.session.episode() {
            let decision = self.decide_update(ep);
            self.now.session.redecide(decision);
        }
    }

    /// The file that plays makes way for another episode: its session ends and nothing of it, nor a
    /// countdown after it, stays.
    pub(crate) fn forget_playback(&mut self, cx: &mut Context<Self>) {
        let out = self.now.close();
        self.handle_outputs(out, cx);
        self.now.clear_finished();
        self.now.closed = None;
        self.now.open = None;
        self.now.started = None;
        self.now.countdown.reset();
    }

    fn media_closed(&mut self, cx: &mut Context<Self>) {
        // Closing the player ends any local HTTP stream while leaving the download running (#398).
        self.stop_active_stream();
        let out = self.now.close();
        self.handle_outputs(out, cx);
        self.expire_closed_update_later(cx);
        self.leave_empty_now_playing(cx);
    }

    /// Clear "Updated to episode N" [`CLOSED_UPDATE_SHOWN`] from now if the player is closed.
    fn expire_closed_update_later(&mut self, cx: &mut Context<Self>) {
        if !self.now.shows_closed_update() {
            return;
        }
        let generation = self.now.close_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CLOSED_UPDATE_SHOWN).await;
            let _ = this.update(cx, |this, cx| {
                if this.now.expire_closed_update(generation) {
                    this.leave_empty_now_playing(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // ---- the next episode (NP-01) ----------------------------------------------------------

    /// The next episode to offer after the one that was watched (on disk, downloading, or
    /// streamable when `stream-playback` is enabled).
    pub fn up_next(&self) -> Option<(AnimeId, u32)> {
        let done = self.now.finished()?;
        let r = done.recognized;
        let (_, next) = neighbor_episodes(&done.numbers, r.number, r.total);
        let next = next?;
        if self
            .library()
            .is_some_and(|l| l.find_episode(r.anime_id, next).is_some())
        {
            return Some((r.anime_id, next));
        }
        let torrents = &self.services.torrents;
        if cfg!(feature = "stream-playback")
            && self.torrent.settings.download.client == seiton_torrent::ClientKind::Builtin
            && (torrents.downloading_episode(r.anime_id, next).is_some()
                || (self.can_stream(r.anime_id, next)
                    && torrents.preloaded_release(r.anime_id, next).is_some()))
        {
            return Some((r.anime_id, next));
        }
        None
    }

    /// Whether Now Playing has something to show to who is on it. Not a reason to open it, or to
    /// show the bar ([`NowPlaying::is_active`]).
    pub fn has_now_page(&self) -> bool {
        let done = |w: Watched| w.recognized.number > 0;
        self.now.is_active() || self.builtin.is_on() || self.now.finished().is_some_and(done)
    }

    fn up_next_file(&self) -> Option<PathBuf> {
        let (id, n) = self.up_next()?;
        Some(self.library()?.find_episode(id, n)?.to_path_buf())
    }

    /// The episode is over: count down to the next one, if auto-next is enabled and it can play.
    /// When the built-in player finishes an episode whose next episode has not aired yet, closes
    /// playback (#414).
    fn episode_over(&mut self, how: Stop, watched: bool, cx: &mut Context<Self>) {
        // #414: Not aired yet -> close the built-in player only after a real watched ending
        // (never on a premature stream EOF at 10%).
        if self.builtin.active
            && how == Stop::End
            && watched
            && let Some(rec) = self.now.recognized.as_ref()
            && rec.number > 0
            && rec.total.is_none_or(|t| rec.number < t)
        {
            let next = rec.number + 1;
            let upcoming = self.anime(rec.anime_id).is_some_and(|a| {
                matches!(
                    seiton_core::episodes::airing(a, next, None, Self::today()),
                    seiton_core::episodes::Airing::Upcoming { .. }
                )
            });
            if upcoming {
                self.stop_builtin_player(cx);
                return;
            }
        }
        if self.builtin.active && !self.settings.mpv.auto_next {
            self.stop_countdown(cx);
            return;
        }
        let countdown = &mut self.now.countdown;
        let Some(run) = countdown.finished(how, watched, Instant::now()) else {
            return;
        };
        if let Some(file) = self.up_next_file() {
            cx.spawn(async move |this, cx| {
                if on_disk(file, cx).await {
                    let _ = this.update(cx, |s, cx| {
                        s.now.countdown.found(run);
                        s.follow_countdown(cx);
                    });
                }
                // Nobody looked: the page need not wait for it any longer.
                cx.background_executor().timer(FOCUS_GRACE).await;
                let _ = this.update(cx, |s, cx| s.follow_countdown(cx));
            })
            .detach();
        } else if cfg!(feature = "stream-playback") && self.up_next().is_some() {
            self.now.countdown.found(run);
            self.follow_countdown(cx);
        } else {
            self.stop_countdown(cx);
        }
    }

    /// Something changed: start, keep or stop the countdown. Called for every change of the
    /// state, see [`start_player`].
    pub(crate) fn follow_countdown(&mut self, cx: &mut Context<Self>) {
        if !self.now.countdown.is_on() {
            return;
        }
        let around = Around {
            page: self.page() == Page::NowPlaying,
            window_active: self.window_active,
            next: self.up_next().is_some(),
            question: matches!(self.now.phase(), Phase::Confirming { .. }),
        };
        if let Some(run) = self.now.countdown.follow(around, Instant::now()) {
            self.run_countdown(run, cx);
            cx.notify();
        } else if !self.now.countdown.is_on() {
            cx.notify();
        }
    }

    pub(crate) fn stop_countdown(&mut self, cx: &mut Context<Self>) {
        if self.now.countdown.is_on() {
            self.now.countdown.stop();
            cx.notify();
        }
    }

    /// The clock of countdown `run`: draws each second (all there is to see with reduced motion),
    /// then plays the next episode. It ends with the countdown.
    fn run_countdown(&mut self, run: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            for _ in 0..countdown::LENGTH.as_secs() {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let runs = this.update(cx, |s, cx| {
                    cx.emit(PlaybackTick);
                    s.now.countdown.runs(run)
                });
                if !matches!(runs, Ok(true)) {
                    return;
                }
            }
            let file = this.read_with(cx, |s, _| s.up_next_file()).ok().flatten();
            let there = match file {
                Some(file) => on_disk(file, cx).await,
                None => cfg!(feature = "stream-playback"),
            };
            let _ = this.update(cx, |s, cx| {
                s.follow_countdown(cx);
                if !s.now.countdown.runs(run) {
                    return;
                }
                s.stop_countdown(cx);
                if there && let Some((id, n)) = s.up_next() {
                    s.play_episode(id, n, cx);
                }
            });
        })
        .detach();
    }

    /// DET-05/06, MATCH-12: identify the playing file and start the update session.
    pub fn recognize(
        &mut self,
        path: Option<String>,
        title: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.now.closed = None;
        // #399: when playing a local stream started by Seiton, use the known anime & episode
        // directly instead of parsing the loopback HTTP address.
        if let Some(stream) = self.now.stream_id.clone()
            && path.as_deref() == Some(stream.url.as_str())
        {
            self.recognize_stream(stream, cx);
            return;
        }
        let rec = self.recognition();
        let roots = self.roots();
        // #430: a file in the library is what the library says it is. The matcher only runs for
        // files it does not know.
        let known = match (path.as_deref(), self.library()) {
            (Some(p), Some(library)) => (p, library.known(std::path::Path::new(p))),
            _ => ("", Known::No),
        };
        let found = match known {
            (_, Known::Ignored) => Err(NotIdentified::NotAnEpisode),
            (
                p,
                Known::File {
                    anime_id,
                    first,
                    episode,
                    kind,
                },
            ) => Ok(identify_known(p, &roots, anime_id, (first, episode), kind)),
            (_, Known::No) => identify(
                path.as_deref(),
                title.as_deref(),
                &roots,
                &rec.container,
                &*rec.data,
            ),
        };
        match found {
            Ok(id) => {
                self.now.unrecognized = None;
                let anime = self
                    .row(id.media_id)
                    .map(|r| r.anime.clone())
                    .or_else(|| rec.data.anime(id.media_id).cloned());
                let total = anime.as_ref().and_then(|a| a.total_episodes());
                let title = anime
                    .as_ref()
                    .map(|a| self.title_of(a))
                    .unwrap_or_else(|| format!("#{}", id.media_id).into());
                // Usually one; a double episode or batch file holds several.
                let numbers: Vec<u32> = if id.kind == FileKind::Main && id.episode > 0 {
                    (id.file.metadata.first_episode.max(1)..=id.episode)
                        .map(|n| n as u32)
                        .collect()
                } else {
                    Vec::new()
                };
                let outside = !roots.is_empty()
                    && path.as_deref().is_none_or(|p| {
                        !seiton_library::is_inside_library(std::path::Path::new(p), &roots)
                    });
                let ep = PlayingEpisode {
                    anime_id: id.media_id,
                    numbers,
                    total,
                    outside_library: outside,
                };
                self.now.main_episode = id.kind == FileKind::Main;
                let decision = self.decide_update(&ep);
                self.now.recognized = Some(Recognized {
                    anime_id: id.media_id,
                    title,
                    number: ep.watched_number().unwrap_or(0),
                    total,
                });
                // #146: only a file holding one episode has a position worth resuming, and
                // only while it is not watched yet (a rewatch leaves no row behind). The size
                // comes from the library index, never from the disk on the UI thread.
                let progress = self.row(id.media_id).map_or(0, |r| r.entry.progress);
                self.now.resume = match ep.numbers.as_slice() {
                    [n] if *n > progress => Some(ResumeTrack {
                        anime_id: id.media_id,
                        episode: *n,
                        file_size: path
                            .as_deref()
                            .and_then(|p| self.library()?.row(std::path::Path::new(p)))
                            .map_or(0, |r| r.size),
                        tracker: ResumeTracker::default(),
                    }),
                    _ => None,
                };
                // NP-13: recognition notification.
                let number = ep
                    .watched_number()
                    .map_or_else(String::new, |n| n.to_string());
                let title = self.now.recognized.as_ref().map(|r| r.title.clone());
                let body = format!("{} · Episode {number}", title.unwrap_or_default());
                let key = path
                    .clone()
                    .unwrap_or_else(|| format!("{}#{number}", id.media_id));
                self.recognition_feedback(&key, true, body.trim_end());
                let config = self.session_config();
                self.now.session.set_config(config);
                if self.now.session.episode() != Some(&ep) {
                    self.now.commit_undo = None;
                }
                let out = self.now.session.start(ep, decision);
                self.handle_outputs(out, cx);
            }
            Err(NotIdentified::NoMatch(_)) => {
                self.now.session.clear();
                self.now.recognized = None;
                self.now.commit_undo = None;
                let name = path
                    .as_deref()
                    .and_then(|p| std::path::Path::new(p).file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .or(title)
                    .unwrap_or_default();
                // SHELL-04 / NP-13: tell the user once per file when they are not looking.
                let key = path.clone().unwrap_or_else(|| name.clone());
                self.recognition_feedback(&key, false, &name);
                self.now.unrecognized = Some(name.into());
            }
            Err(_) => {
                self.now.session.clear();
                self.now.recognized = None;
                self.now.unrecognized = None;
                self.now.commit_undo = None;
                self.leave_empty_now_playing(cx);
            }
        }
    }

    /// #399: start a Now Playing update + resume session for a local torrent stream started by
    /// Seiton, using the torrent file's full size so resume positions carry over once finished.
    fn recognize_stream(&mut self, stream: StreamIdentity, cx: &mut Context<Self>) {
        self.now.unrecognized = None;
        let anime = self
            .row(stream.anime_id)
            .map(|r| r.anime.clone())
            .or_else(|| self.anime(stream.anime_id).cloned());
        let total = anime.as_ref().and_then(|a| a.total_episodes());
        let title = anime
            .as_ref()
            .map(|a| self.title_of(a))
            .unwrap_or_else(|| format!("#{}", stream.anime_id).into());
        let ep = PlayingEpisode {
            anime_id: stream.anime_id,
            numbers: vec![stream.episode],
            total,
            outside_library: false,
        };
        self.now.main_episode = true;
        let decision = self.decide_update(&ep);
        self.now.recognized = Some(Recognized {
            anime_id: stream.anime_id,
            title,
            number: stream.episode,
            total,
        });
        let progress = self.row(stream.anime_id).map_or(0, |r| r.entry.progress);
        self.now.resume = (stream.episode > progress).then(|| ResumeTrack {
            anime_id: stream.anime_id,
            episode: stream.episode,
            file_size: stream.file_size,
            tracker: ResumeTracker::default(),
        });
        let config = self.session_config();
        self.now.session.set_config(config);
        if self.now.session.episode() != Some(&ep) {
            self.now.commit_undo = None;
        }
        let out = self.now.session.start(ep, decision);
        self.handle_outputs(out, cx);
    }

    fn handle_outputs(&mut self, outputs: Vec<Output>, cx: &mut Context<Self>) {
        for o in outputs {
            match o {
                Output::Commit { anime_id, number } => self.commit_episode(anime_id, number, cx),
                Output::ConfirmationRequested => {
                    if !self.window_active
                        && let Some(r) = &self.now.recognized
                    {
                        // NP-07
                        seiton_platform::shell::notify(
                            "Confirm list update",
                            &format!("{} episode {}", r.title, r.number),
                        );
                    }
                }
            }
        }
    }

    /// NP-06: write the episode; anime not on the list are added first (Watching). Does not
    /// push a toast: the Now Playing bar and page show "Updated to episode N" with Undo.
    fn commit_episode(&mut self, anime_id: AnimeId, number: u32, cx: &mut Context<Self>) {
        // #146: a watched episode has nothing left to resume.
        if self.positions.remove(&(anime_id, number)).is_some() {
            let store = &self.services.store;
            store
                .position_delete(anime_id, number)
                .or_log("the resume position");
        }
        let anime = self
            .row(anime_id)
            .map(|r| r.anime.clone())
            .or_else(|| self.anime(anime_id).cloned())
            .or_else(|| self.services.store.get_anime(anime_id).or_log("the anime"));
        let Some(anime) = anime else {
            return;
        };
        let before = self.entry_before(anime_id);
        // The list moved on in the meantime (#431).
        if goes_back(before.as_ref(), number) {
            self.now.session.uncommit();
            return;
        }
        if before.is_none() {
            let saved = self.services.store.upsert_anime(&anime, Self::now());
            if self
                .report(saved, "add the anime to the list", cx)
                .is_none()
            {
                return;
            }
        }
        let total = anime.total_episodes();
        let number = total.map_or(number, |t| number.min(t));
        let next = seiton_core::edit::entry_with_episode_watched(
            &anime,
            before.as_ref(),
            number,
            Self::today(),
        );
        if before.as_ref() == Some(&next) {
            return;
        }
        if self.save_entry(anime_id, next, cx) {
            self.now.commit_undo = Some(Undo {
                kind: UndoKind::Episode,
                before: vec![(anime_id, before)],
            });
        }
    }

    /// Undo the automatic (or confirmed) Now Playing list update, reusing `AppState::restore_entries`.
    pub fn undo_commit(&mut self, cx: &mut Context<Self>) {
        let Some(undo) = self.now.commit_undo.take() else {
            return;
        };
        self.now.countdown.stop();
        self.restore_entries(undo.before, cx);
        if self.now.media.is_none() {
            self.now.clear_finished();
        } else {
            self.now.session.uncommit();
        }
        self.leave_empty_now_playing(cx);
        self.update_tray();
        cx.notify();
    }

    /// "Mark watched" / "Update to N", also for the episode that closed last.
    pub fn accept_update(&mut self, cx: &mut Context<Self>) {
        self.now.reopen_closed();
        let out = self.now.session.accept();
        self.handle_outputs(out, cx);
        if self.now.media.is_none() && self.now.phase() != Phase::Committed {
            self.now.clear_finished();
        }
        // The Undo of what was answered after the player closed goes away as well.
        self.expire_closed_update_later(cx);
        cx.notify();
    }

    /// "Cancel" / "Ignore".
    pub fn cancel_update(&mut self, cx: &mut Context<Self>) {
        self.now.session.cancel();
        if self.now.media.is_none() {
            self.now.clear_finished();
            self.leave_empty_now_playing(cx);
        }
        self.update_tray();
        cx.notify();
    }

    /// MEDIA-04 / MATCH-11: the unrecognized media is `anime`; its title becomes a user synonym,
    /// and a library file is matched to it like "Match..." does (#430).
    pub fn set_now_playing(&mut self, anime: AnimeId, cx: &mut Context<Self>) {
        let Some((path, title)) = self.now.media.clone() else {
            return;
        };
        let parsed = path
            .as_deref()
            .and_then(|p| std::path::Path::new(p).file_name())
            .map(|n| seiton_matching::ParsedData::parse(&n.to_string_lossy()).title)
            .or_else(|| {
                title
                    .as_deref()
                    .map(|t| seiton_matching::ParsedData::parse(t).title)
            })
            .filter(|t| !t.is_empty());
        if let Some(t) = parsed {
            let mut u = self.user.get(&anime).cloned().unwrap_or_default();
            if !u.synonyms.iter().any(|s| s.eq_ignore_ascii_case(&t)) {
                u.synonyms.push(t);
                let saved = self.services.store.set_anime_user(anime, &u);
                self.report(saved, "save the learned title", cx);
            }
        }
        self.reload_rows(&[anime]);
        let row = path.as_deref().and_then(|p| {
            let library = self.library()?;
            Some(library.row(std::path::Path::new(p))?.path.clone())
        });
        if let Some(file) = row {
            let rec = self.recognition();
            let episodes = identify_as(&file, &self.roots(), anime, &rec.container, &*rec.data);
            if let Some(episodes) = episodes {
                let saved = self.store_match(&file, anime, episodes);
                self.report(saved, "match the file", cx);
            }
        }
        self.recognize(path, title, cx);
        cx.notify();
    }

    /// The library file at `path` was matched by hand (#241): when it is playing, recognize it
    /// anew.
    pub(crate) fn recognize_again(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some((Some(playing), title)) = self.now.media.clone() else {
            return;
        };
        if normalize_path(&playing) == normalize_path(path) {
            self.recognize(Some(playing), title, cx);
        }
    }

    // ---- library ------------------------------------------------------------------------------

    /// Rebuild the episode index in the background (LIBR-02/03), fetching missing mappings and
    /// tree nodes first when online.
    /// LIBR-05: the scan is incremental over the persistent index (see `library_ops`).
    pub fn rebuild_library(&mut self, cx: &mut Context<Self>) {
        self.scan_library(false, false, cx);
    }

    /// LIBR-01: add folders (deduplicated case-insensitively) and rescan.
    pub fn add_library_folders(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let folders = &mut self.settings.library.folders;
        let before = folders.len();
        for p in paths {
            let key = p.to_string_lossy().to_lowercase();
            if !folders
                .iter()
                .any(|f| f.to_string_lossy().to_lowercase() == key)
            {
                folders.push(p);
            }
        }
        if folders.len() != before {
            self.save_settings();
            self.rebuild_library(cx);
            self.restart_watcher(cx);
        }
        cx.notify();
    }

    /// Remove a library folder and rescan (clears the index when none are left).
    pub fn remove_library_folder(&mut self, folder: &std::path::Path, cx: &mut Context<Self>) {
        self.settings.library.folders.retain(|f| f != folder);
        self.save_settings();
        self.update_torrent_settings(|t| {
            seiton_torrent::download::library_folder_removed(&mut t.download, folder)
        });
        if self.settings.library.folders.is_empty() {
            self.set_library(None);
            self.recognition_cache = None;
            let cleared = self.services.store.local_files_retain_roots(&[]);
            self.report(cleared, "clear the library index", cx);
        } else {
            self.rebuild_library(cx);
        }
        self.restart_watcher(cx);
        cx.notify();
    }

    /// LIBR-04: play the next episode with mpv.
    pub fn play_next(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        let entry = self.row(id).map(|r| r.entry.clone());
        let total = self.row(id).and_then(|r| r.anime.total_episodes());
        let n = seiton_library::next_episode_number(entry.as_ref(), total);
        self.play_episode(id, n, cx);
    }

    /// Folder of an anime: the user setting, else where its files are.
    pub fn anime_folder(&self, id: AnimeId) -> Option<PathBuf> {
        resolve_anime_folder(self.user.get(&id), self.library().map(Arc::as_ref), id)
    }

    /// Folder of an anime from state alone, without touching the disk (placeholders, #303).
    pub fn known_anime_folder(&self, id: AnimeId) -> Option<PathBuf> {
        resolve_known_anime_folder(self.user.get(&id), self.library().map(Arc::as_ref), id)
    }

    /// Whether "Open folder" has somewhere to go, without disk access (#303).
    pub fn has_anime_folder(&self, id: AnimeId) -> bool {
        self.known_anime_folder(id).is_some()
    }

    pub fn open_folder(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        match self.anime_folder(id) {
            Some(p) => {
                if let Err(e) = seiton_platform::shell::open_path(&p) {
                    self.flash(format!("Could not open folder: {e}"), true);
                }
            }
            None => self.flash("No folder for this anime", false),
        }
        cx.notify();
    }

    pub(crate) fn player_command(&self, command: PlayerCommand) {
        if let Some(commands) = &self.player_commands {
            let _ = commands.try_send(command);
        }
    }

    /// Pause or resume the active player (sets the wanted state directly).
    pub fn set_paused(&self, paused: bool) {
        if self.builtin.active {
            self.builtin
                .send(seiton_player::EmbeddedCommand::Pause(paused));
        } else {
            self.player_command(PlayerCommand::Pause(paused));
        }
    }

    /// Seek the active player to `seconds`.
    pub fn seek_to(&self, seconds: f64) {
        if self.builtin.active {
            self.builtin
                .send(seiton_player::EmbeddedCommand::Seek(seconds));
        } else {
            self.player_command(PlayerCommand::Seek(seconds));
        }
    }

    /// The X on Now Playing: enough for now. Closes mpv when it is still open, and nothing starts
    /// by itself. The position is saved when it disconnects, as when the user closes it. With
    /// nothing left to stop it closes the page; the bottom bar keeps an Undo that is still there.
    pub fn stop_watching(&mut self, cx: &mut Context<Self>) {
        if self.builtin.is_on() {
            self.stop_builtin_player(cx);
            return;
        }
        let counts = self.now.countdown.is_on();
        self.stop_countdown(cx);
        if self.now.open.is_some() {
            self.now.stopping = true;
            self.player_command(PlayerCommand::Quit);
        } else if !counts {
            self.now.closed = None;
            self.leave_now_playing(cx);
        }
    }

    /// Files at `path`, or below it, are about to go: stop watching one of them. Whether that was
    /// so, and the player needs [`FILE_CLOSES`] to let go of it.
    pub(crate) fn stop_watching_below(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        let open = self.now.open.as_ref().and_then(|(open, _)| open.as_deref());
        let playing = !path.as_os_str().is_empty()
            && open.is_some_and(|open| Path::new(open).starts_with(path));
        if playing {
            self.stop_watching(cx);
        }
        playing
    }

    /// Tray tooltip and badge (NP-14).
    pub fn update_tray(&mut self) {
        let (tip, badge) = match (self.now.playing(), &self.now.unrecognized) {
            (Some(r), _) => (
                if r.number > 0 {
                    format!("Watching: {} #{}", r.title, r.number)
                } else {
                    format!("Watching: {}", r.title)
                },
                seiton_platform::tray::TrayBadge::Recognized,
            ),
            (None, Some(t)) => (
                format!("Not recognized: {t}"),
                seiton_platform::tray::TrayBadge::Unrecognized,
            ),
            _ => ("Seiton".to_string(), seiton_platform::tray::TrayBadge::None),
        };
        if let Some(tray) = &mut self.tray {
            tray.set_tooltip(&tip);
            tray.set_badge(badge);
        }
    }
}

/// Steps of the Now Playing progress bar that count as a move: under a pixel at its widest,
/// even on a 2x screen.
const BAR_STEPS: f64 = 2000.0;

/// What the Now Playing page shows of a playback position: the clock in whole seconds (as
/// `now_playing::clock` cuts them) and the progress bar in [`BAR_STEPS`].
fn shown_position(p: Option<(f64, f64)>) -> Option<(u64, u64, u64)> {
    p.map(|(t, d)| {
        let bar = if d > 0.0 {
            (t / d).clamp(0.0, 1.0) * BAR_STEPS
        } else {
            0.0
        };
        (t.max(0.0) as u64, d.max(0.0) as u64, bar as u64)
    })
}

/// Whether two playback positions look the same on screen (#246).
fn same_clock(a: Option<(f64, f64)>, b: Option<(f64, f64)>) -> bool {
    shown_position(a) == shown_position(b)
}

/// How often to look for mpv while none is running (DET-01).
const MPV_POLL: Duration = Duration::from_secs(3);

/// The mpv watcher's settings: the IPC name (SET-MPV-01).
pub fn watch_config(settings: &seiton_store::Settings) -> WatchConfig {
    WatchConfig {
        name: settings.mpv.ipc_name.clone(),
        poll: MPV_POLL,
    }
}

/// Spawn the mpv watcher and feed its events into the state. The watcher follows later
/// settings changes through `AppState::player_watch` (#239).
pub fn start_player(state: &gpui::Entity<AppState>, cx: &mut gpui::App) {
    let (config, config_rx) = tokio::sync::watch::channel(watch_config(&state.read(cx).settings));
    state.update(cx, |s, _| s.player_watch = Some(config));
    let (commands, commands_rx) = async_channel::unbounded();
    state.update(cx, |s, _| s.player_commands = Some(commands));
    // Leaving the page, losing focus, a library that changed: whatever happens to the countdown
    // is a change of the state.
    cx.observe(state, |state, cx| {
        if state.read(cx).now.countdown.is_on() {
            state.update(cx, |s, cx| s.follow_countdown(cx));
        }
    })
    .detach();
    let (tx, rx) = async_channel::unbounded();
    gpui_tokio::Tokio::handle(cx).spawn(seiton_player::mpv::watch(config_rx, commands_rx, tx));
    let weak = state.downgrade();
    cx.spawn(async move |cx| {
        while let Ok(ev) = rx.recv().await {
            if weak
                .update(cx, |s, cx| {
                    // #406: one player at a time — ignore external mpv while built-in plays.
                    if !s.builtin.active {
                        s.on_player_event(ev, cx);
                    }
                })
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

/// Whether `file` exists, asked off the UI thread: a share can hang.
async fn on_disk(file: PathBuf, cx: &gpui::AsyncApp) -> bool {
    cx.background_spawn(async move { file.is_file() }).await
}

/// Episode numbers before and after the playing file. For a double episode like 5–6,
/// previous is 4 (before the first) and next is 7 (after the last).
pub(crate) fn neighbor_episodes(
    numbers: &[u32],
    fallback: u32,
    total: Option<u32>,
) -> (Option<u32>, Option<u32>) {
    let first = numbers
        .iter()
        .copied()
        .filter(|&n| n > 0)
        .min()
        .or_else(|| (fallback > 0).then_some(fallback));
    let last = numbers
        .iter()
        .copied()
        .filter(|&n| n > 0)
        .max()
        .or_else(|| (fallback > 0).then_some(fallback));
    let prev = first.filter(|&n| n > 1).map(|n| n - 1);
    let next = last
        .and_then(|n| n.checked_add(1))
        .filter(|&n| total.is_none_or(|t| n <= t));
    (prev, next)
}

/// Folder of an anime: an existing directory set by the user, else where its files are.
fn resolve_anime_folder(
    user: Option<&seiton_core::AnimeUserSettings>,
    library: Option<&seiton_library::LibraryIndex>,
    id: AnimeId,
) -> Option<PathBuf> {
    user.map(|u| u.folder.trim())
        .filter(|f| !f.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .or_else(|| library.and_then(|l| l.folder_of(id)))
}

/// Same order as [`resolve_anime_folder`], from memory only (no disk access while drawing).
fn resolve_known_anime_folder(
    user: Option<&seiton_core::AnimeUserSettings>,
    library: Option<&seiton_library::LibraryIndex>,
    id: AnimeId,
) -> Option<PathBuf> {
    user.map(|u| u.folder.trim())
        .filter(|f| !f.is_empty())
        .map(PathBuf::from)
        .or_else(|| library.and_then(|l| l.known_folder(id)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anime_folder_requires_an_existing_directory_and_falls_back_to_library() {
        let dir = tempfile::tempdir().unwrap();
        let lib_dir = dir.path().join("LibShow");
        let user_dir = dir.path().join("UserShow");
        let file = dir.path().join("not-a-dir.mkv");
        std::fs::create_dir_all(&lib_dir).unwrap();
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::write(&file, b"x").unwrap();

        let lib = seiton_library::LibraryIndex::from_rows(
            vec![seiton_store::LocalFileRow {
                path: lib_dir.join("Ep 01.mkv").to_string_lossy().into_owned(),
                media_id: Some(AnimeId(1)),
                episode: Some(1),
                kind: "main".into(),
                ..Default::default()
            }],
            vec![],
        );
        let user = |p: &std::path::Path| seiton_core::AnimeUserSettings {
            folder: p.to_string_lossy().into_owned(),
            ..Default::default()
        };
        assert_eq!(
            resolve_anime_folder(Some(&user(&user_dir)), Some(&lib), AnimeId(1)),
            Some(user_dir.clone())
        );
        // A regular file is not a folder: fall back to the library folder, as download_path does.
        assert_eq!(
            resolve_anime_folder(Some(&user(&file)), Some(&lib), AnimeId(1)),
            Some(lib_dir.clone())
        );
        assert_eq!(
            resolve_anime_folder(
                Some(&user(&dir.path().join("gone"))),
                Some(&lib),
                AnimeId(1)
            ),
            Some(lib_dir.clone())
        );
        assert_eq!(
            resolve_anime_folder(None, Some(&lib), AnimeId(1)),
            Some(lib_dir.clone())
        );
        // Without touching disk, known_anime_folder still picks user setting then library.
        let fake = std::path::PathBuf::from("nonexistent/folder");
        assert_eq!(
            resolve_known_anime_folder(Some(&user(&fake)), Some(&lib), AnimeId(1)),
            Some(fake)
        );
        assert_eq!(
            resolve_known_anime_folder(None, Some(&lib), AnimeId(1)),
            Some(lib_dir)
        );
    }

    /// #251: a list edit that changes neither the cached metadata nor the candidates keeps
    /// the recognition data; only what changed is rebuilt.
    #[test]
    fn recognition_is_rebuilt_only_for_what_changed() {
        let store = seiton_store::Store::open_in_memory().unwrap();
        let anime = |id: u32, title: &str| {
            let mut a = seiton_core::Anime::new(AnimeId(id));
            a.titles.romaji = title.into();
            a
        };
        store.upsert_anime(&anime(1, "Show"), 10).unwrap();
        let loads = std::cell::Cell::new(0);
        let build = |last, ids: &[u32]| {
            Recognition::refreshed(
                last,
                store.metadata_version(),
                || {
                    loads.set(loads.get() + 1);
                    StoreEpisodeData::load(&store)
                },
                |data| {
                    ids.iter()
                        .filter_map(|id| data.anime(AnimeId(*id)))
                        .map(|a| MatchMedia::from_anime(a, None, 0))
                        .collect()
                },
            )
        };
        let first = build(None, &[1]);
        assert_eq!(loads.get(), 1);

        // A progress edit: nothing recognition reads has changed.
        let same = build(Some(first.clone()), &[1]);
        assert!(Arc::ptr_eq(&first, &same));
        assert_eq!(loads.get(), 1);

        // Other candidates (an anime left the list): a new container over the same data.
        let fewer = build(Some(same), &[]);
        assert!(!Arc::ptr_eq(&first, &fewer));
        assert!(Arc::ptr_eq(&first.data, &fewer.data));
        assert_eq!(loads.get(), 1);

        // The cache was written (refreshed metadata, a new mapping): read it again.
        store.upsert_anime(&anime(2, "Other"), 11).unwrap();
        let reloaded = build(Some(fewer), &[1, 2]);
        assert_eq!(loads.get(), 2);
        assert!(reloaded.data.anime(AnimeId(2)).is_some());
        store
            .clear_cache(seiton_store::cache::CacheKind::Mapping)
            .unwrap();
        build(Some(reloaded), &[1, 2]);
        assert_eq!(loads.get(), 3);
    }

    fn playing_episode_2(now: &mut NowPlaying, decision: Decision) {
        now.media = Some((Some("E:/Anime/Show - 02.mkv".into()), None));
        now.recognized = Some(Recognized {
            anime_id: AnimeId(1),
            title: "Show".into(),
            number: 2,
            total: Some(12),
        });
        let ep = PlayingEpisode {
            anime_id: AnimeId(1),
            numbers: vec![2],
            total: Some(12),
            outside_library: false,
        };
        now.session.start(ep, decision);
    }

    #[test]
    fn only_the_file_seiton_started_opens_now_playing_and_once() {
        let mut now = NowPlaying::default();
        assert!(!now.take_started(Some("E:/Anime/Show - 02.mkv")));
        now.started = Some("E:\\Anime\\Show - 02.mkv".into());
        // mpv still reports the file from before, or nothing.
        assert!(!now.take_started(Some("E:/Anime/Show - 01.mkv")));
        assert!(!now.take_started(None));
        assert!(now.take_started(Some("E:/Anime/Show - 02.mkv")));
        assert!(!now.take_started(Some("E:/Anime/Show - 02.mkv")));
    }

    #[test]
    fn every_episode_in_the_open_file_is_playing() {
        let mut now = NowPlaying::default();
        playing_episode_2(&mut now, Decision::Allow);
        now.session.start(
            PlayingEpisode {
                anime_id: AnimeId(1),
                numbers: vec![2, 3],
                total: Some(12),
                outside_library: false,
            },
            Decision::Allow,
        );
        let playing = |now: &NowPlaying| (1..=4).filter(|&n| now.is_playing(AnimeId(1), n)).count();
        assert_eq!(playing(&now), 2);
        assert!(now.is_playing(AnimeId(1), 3) && !now.is_playing(AnimeId(2), 3));
        now.close();
        assert_eq!(playing(&now), 0);
    }

    /// #246: positions within the same shown second and bar step draw nothing new.
    #[test]
    fn position_redraws_only_when_the_shown_clock_or_bar_moves() {
        let ep = 1440.0;
        assert!(same_clock(Some((61.3, ep)), Some((61.8, ep))));
        assert!(same_clock(None, None));
        // The first position, the next second, another duration, playback gone.
        assert!(!same_clock(None, Some((0.0, ep))));
        assert!(!same_clock(Some((61.9, ep)), Some((62.0, ep))));
        assert!(!same_clock(Some((61.0, ep)), Some((61.0, 1500.0))));
        assert!(!same_clock(Some((61.0, ep)), None));
        // A short clip moves the bar within one second.
        assert!(!same_clock(Some((10.0, 30.0)), Some((10.5, 30.0))));
        // No duration yet, or a position past it: the bar is empty or full.
        assert!(same_clock(Some((5.2, 0.0)), Some((5.7, 0.0))));
        assert!(same_clock(Some((1500.2, ep)), Some((1500.7, ep))));
    }

    #[test]
    fn watch_config_follows_the_settings() {
        let mut s = seiton_store::Settings::default();
        s.mpv.ipc_name = "my-mpv".into();
        let c = watch_config(&s);
        assert_eq!(c.name, "my-mpv");
        assert_eq!(c.poll, MPV_POLL);
    }

    #[test]
    fn closing_after_the_update_keeps_undo_only_while_available() {
        let mut now = NowPlaying::default();
        playing_episode_2(&mut now, Decision::Allow);
        assert!(now.playing().is_some());
        now.session.position(10.0, 1440.0);
        assert!(!now.session.position(1300.0, 1440.0).is_empty());
        now.commit_undo = Some(Undo {
            kind: UndoKind::Episode,
            before: vec![(AnimeId(1), None)],
        });
        assert!(now.close().is_empty());
        // "Updated to episode 2" + Undo stays while undo is available, but nothing is playing.
        assert_eq!(now.phase(), Phase::Committed);
        assert!(now.recognized.is_some());
        assert!(now.is_active());
        assert!(now.playing().is_none());

        // Without an available Undo snapshot, closing clears everything.
        let mut now = NowPlaying::default();
        playing_episode_2(&mut now, Decision::Allow);
        now.session.position(10.0, 1440.0);
        assert!(!now.session.position(1300.0, 1440.0).is_empty());
        assert!(now.close().is_empty());
        assert_eq!(now.phase(), Phase::Idle);
        assert!(!now.is_active());
    }

    #[test]
    fn a_closed_update_expires_but_never_a_newer_session() {
        let update_and_close = |now: &mut NowPlaying| {
            playing_episode_2(now, Decision::Allow);
            now.session.accept();
            now.commit_undo = Some(Undo {
                kind: UndoKind::Episode,
                before: vec![(AnimeId(1), None)],
            });
            now.close();
            now.close_generation
        };
        let mut now = NowPlaying::default();
        let first = update_and_close(&mut now);

        // Playing again within the 30 seconds: the timer of the first close does nothing.
        playing_episode_2(&mut now, Decision::Allow);
        assert!(!now.expire_closed_update(first));
        assert!(now.playing().is_some());

        // Nor after that one closed as well; its own timer clears it.
        let second = update_and_close(&mut now);
        assert!(!now.expire_closed_update(first));
        assert!(now.is_active());
        assert!(now.expire_closed_update(second));
        assert_eq!(now.phase(), Phase::Idle);
        assert!(!now.is_active());
        assert!(now.commit_undo.is_none());
    }

    /// Undone after the player closed, or never updated: it can still be marked watched.
    #[test]
    fn a_closed_episode_can_still_be_marked() {
        let mut now = NowPlaying::default();
        playing_episode_2(&mut now, Decision::Deny(DenyReason::OutsideLibrary));
        now.reopen_closed();
        assert_eq!(now.phase(), Phase::Denied(DenyReason::OutsideLibrary));
        now.position = Some((1300.0, 1440.0));
        now.close();
        assert!(!now.is_active());
        let first = now.close_generation;
        now.reopen_closed();
        assert_eq!(now.session.accept().len(), 1);
        assert_eq!(now.recognized.as_ref().unwrap().number, 2);
        assert!(!now.expire_closed_update(first));
        assert!(now.expire_closed_update(now.close_generation));
        // Nothing closed: nothing to mark.
        let mut now = NowPlaying::default();
        now.reopen_closed();
        assert_eq!(now.phase(), Phase::Idle);
    }

    #[test]
    fn closing_before_the_update_clears_everything() {
        for decision in [Decision::Allow, Decision::Confirm] {
            let mut now = NowPlaying::default();
            playing_episode_2(&mut now, decision);
            assert!(now.close().is_empty());
            assert_eq!(now.phase(), Phase::Idle);
            assert!(!now.is_active());
            assert!(now.playing().is_none());
        }
    }

    /// The next episode is offered after a watched one only, whatever the list did with it.
    #[test]
    fn only_a_watched_episode_is_finished() {
        let closed_at = |at: f64, decision| {
            let mut now = NowPlaying::default();
            playing_episode_2(&mut now, decision);
            now.position = Some((at, 1440.0));
            assert!(now.finished().is_none(), "it is playing");
            now.close();
            // mpv itself closes after the file: that changes nothing.
            now.close();
            assert!(!now.is_active());
            now.finished()
        };
        assert!(closed_at(700.0, Decision::Allow).is_none());
        let done = closed_at(1300.0, Decision::Allow).unwrap();
        assert_eq!((done.recognized.number, done.numbers), (2, vec![2]));
        // Watched before.
        let again = Decision::Deny(DenyReason::AlreadyWatched);
        assert!(closed_at(1300.0, again).is_some());

        // "Update now" halfway is watched too, and stays after the update is gone.
        let mut now = NowPlaying::default();
        playing_episode_2(&mut now, Decision::Allow);
        now.position = Some((700.0, 1440.0));
        now.session.accept();
        now.close();
        now.clear_finished();
        assert!(now.finished().is_some());

        // Not recognized: nothing comes next.
        let mut now = NowPlaying {
            unrecognized: Some("x".into()),
            media: Some((Some("/x.mkv".into()), None)),
            position: Some((1300.0, 1440.0)),
            ..Default::default()
        };
        now.close();
        assert!(now.finished().is_none());
    }

    /// `keep-open`: finished while mpv still has the file, until it is taken from its end.
    #[test]
    fn an_open_file_at_its_end_is_finished() {
        let mut now = NowPlaying::default();
        playing_episode_2(&mut now, Decision::Allow);
        now.at_end = true;
        // A file that breaks off is at its end too.
        now.position = Some((300.0, 1440.0));
        assert!(now.finished().is_none());
        now.position = Some((1440.0, 1440.0));
        assert!(now.finished().is_some() && now.playing().is_some());
        now.at_end = false;
        assert!(now.finished().is_none());
        now.at_end = true;
        now.close();
        assert!(now.finished().is_some() && !now.at_end);
    }

    #[test]
    fn neighbors_handle_single_and_double_episodes() {
        assert_eq!(neighbor_episodes(&[1], 1, Some(12)), (None, Some(2)));
        assert_eq!(neighbor_episodes(&[5], 5, Some(12)), (Some(4), Some(6)));
        assert_eq!(neighbor_episodes(&[12], 12, Some(12)), (Some(11), None));
        assert_eq!(neighbor_episodes(&[12], 12, None), (Some(11), Some(13)));
        // Double episode: previous is before the first, next is after the last.
        assert_eq!(neighbor_episodes(&[1, 2], 2, Some(12)), (None, Some(3)));
        assert_eq!(neighbor_episodes(&[5, 6], 6, Some(12)), (Some(4), Some(7)));
        assert_eq!(neighbor_episodes(&[11, 12], 12, Some(12)), (Some(10), None));
        // Unnumbered / special has no neighbors.
        assert_eq!(neighbor_episodes(&[], 0, Some(12)), (None, None));
        // Single-episode movie falls back to 1 and has neither prev nor next.
        assert_eq!(neighbor_episodes(&[], 1, Some(1)), (None, None));
    }

    #[test]
    fn a_due_confirmation_outlives_the_file() {
        let mut now = NowPlaying::default();
        playing_episode_2(&mut now, Decision::Confirm);
        now.session.position(10.0, 1440.0);
        assert!(!now.session.position(1300.0, 1440.0).is_empty());
        assert!(now.close().is_empty());
        // The skip-ahead question stays on screen; nothing is playing.
        assert_eq!(now.phase(), Phase::Confirming { due: true });
        assert!(now.recognized.is_some());
        assert!(now.playing().is_none());
    }

    #[test]
    fn old_settings_with_removed_keys_update_automatically_at_percent_threshold() {
        let json = r#"{
            "version": 2,
            "recognition": {
                "percent_threshold": 85,
                "ask_confirmation": true,
                "update_delay_secs": 120,
                "wait_for_close": true,
                "pause_countdown_while_paused": true
            }
        }"#;
        let path =
            std::env::temp_dir().join(format!("seiton-old-settings-{}.json", std::process::id()));
        std::fs::write(&path, json).unwrap();
        let settings = seiton_store::Settings::load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let r = &settings.recognition;
        let ahead = match r.episode_ahead {
            EpisodeAhead::Allow => AheadPolicy::Allow,
            EpisodeAhead::Confirm => AheadPolicy::Confirm,
            EpisodeAhead::Ignore => AheadPolicy::Ignore,
        };
        let ep = PlayingEpisode {
            anime_id: AnimeId(1),
            numbers: vec![1],
            total: Some(12),
            outside_library: false,
        };
        let decision = decide(&ep, None, r.ignore_outside_library, ahead);
        assert_eq!(decision, Decision::Allow);

        let mut session = NowPlayingSession::new(SessionConfig {
            percent: r.percent(),
        });
        assert!(session.start(ep, decision).is_empty());
        assert_eq!(session.phase(), Phase::Watching { percent: 85 });
        assert!(session.position(10.0, 1440.0).is_empty());
        assert_eq!(
            session.position(1230.0, 1440.0),
            vec![Output::Commit {
                anime_id: AnimeId(1),
                number: 1,
            }]
        );
        assert_eq!(session.phase(), Phase::Committed);
    }
}
