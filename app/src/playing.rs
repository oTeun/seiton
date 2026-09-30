//! Now playing (M4): mpv events -> recognition -> update session -> list edits, plus the
//! library index (play next, open folder). Methods on `AppState`; the bar is in `nowbar.rs`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, SharedString};
use seiton_core::{AnimeId, ListStatus};
use seiton_library::{LibraryIndex, ScanOptions, StoreEpisodeData};
use seiton_matching::{
    FileKind, MatchMedia, MediaContainer, NotIdentified, candidate_ids, identify,
};
use seiton_player::{
    AheadPolicy, Decision, NowPlayingSession, Output, Phase, PlayerEvent, PlayingEpisode,
    SessionConfig, decide,
};
use seiton_store::settings::EpisodeAhead;

use crate::state::AppState;

/// What is playing, as shown in the now-playing bar.
#[derive(Clone, Debug)]
pub struct Recognized {
    pub anime_id: AnimeId,
    pub title: SharedString,
    pub number: u32,
    pub total: Option<u32>,
}

/// Playback state (NP-01..09).
pub struct NowPlaying {
    pub session: NowPlayingSession,
    pub recognized: Option<Recognized>,
    /// Title of media that was not recognized (manual match, MEDIA-04).
    pub unrecognized: Option<SharedString>,
    /// Raw media of the current playback (for manual match).
    pub media: Option<(Option<String>, Option<String>)>,
    pub connected: bool,
    ticking: bool,
}

impl Default for NowPlaying {
    fn default() -> Self {
        NowPlaying {
            session: NowPlayingSession::new(SessionConfig::default()),
            recognized: None,
            unrecognized: None,
            media: None,
            connected: false,
            ticking: false,
        }
    }
}

impl NowPlaying {
    pub fn phase(&self) -> Phase {
        self.session.phase()
    }
}

/// The recognition candidates: list anime plus cached one-hop relations (MATCH-05), and the
/// user's synonyms (MATCH-11).
pub struct Recognition {
    pub container: Arc<MediaContainer>,
    pub data: Arc<StoreEpisodeData>,
}

impl AppState {
    fn session_config(&self) -> SessionConfig {
        let r = &self.settings.recognition;
        SessionConfig {
            delay_secs: r.update_delay_secs.min(3600),
            wait_for_close: r.wait_for_close,
            percent: r.percent(),
            pause_while_paused: r.pause_countdown_while_paused,
        }
    }

    /// Recognition data, rebuilt after the list or caches change.
    pub fn recognition(&mut self) -> Arc<Recognition> {
        if let Some(r) = &self.recognition_cache {
            return r.clone();
        }
        let store = &self.services.store;
        let data = StoreEpisodeData::load(store);
        let listed: Vec<_> = self.rows.iter().map(|r| r.anime.clone()).collect();
        let media: Vec<MatchMedia> = candidate_ids(listed.iter())
            .into_iter()
            .filter_map(|id| {
                data.anime(id)
                    .cloned()
                    .or_else(|| listed.iter().find(|a| a.id == id).cloned())
            })
            .map(|a| MatchMedia::from_anime(&a, self.user.get(&a.id)))
            .collect();
        let r = Arc::new(Recognition {
            container: Arc::new(MediaContainer::new(media)),
            data: Arc::new(data),
        });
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
        match ev {
            PlayerEvent::Connected => self.now.connected = true,
            PlayerEvent::Disconnected => {
                self.now.connected = false;
                self.media_closed(cx);
            }
            PlayerEvent::MediaChanged { path, title } => {
                if self.settings.recognition.detection_enabled {
                    self.now.media = Some((path.clone(), title.clone()));
                    self.recognize(path, title, cx);
                }
            }
            PlayerEvent::Position { time_pos, duration } => {
                let out = self.now.session.position(time_pos, duration);
                self.handle_outputs(out, cx);
            }
            PlayerEvent::Paused(p) => self.now.session.set_paused(p),
            PlayerEvent::Stopped => self.media_closed(cx),
        }
        self.update_tray();
        cx.notify();
    }

    fn media_closed(&mut self, cx: &mut Context<Self>) {
        let out = self.now.session.media_closed();
        self.handle_outputs(out, cx);
        if matches!(self.now.session.phase(), Phase::Idle) {
            self.now.recognized = None;
        }
        self.now.unrecognized = None;
        self.now.media = None;
    }

    /// DET-05/06, MATCH-12: identify the playing file and start the update session.
    pub fn recognize(
        &mut self,
        path: Option<String>,
        title: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let rec = self.recognition();
        let roots = self.roots();
        match identify(
            path.as_deref(),
            title.as_deref(),
            &roots,
            &rec.container,
            &*rec.data,
        ) {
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
                // Batch files carry a range; single files their hydrated episode.
                let numbers: Vec<u32> = if id.kind == FileKind::Main
                    && !id.file.parsed.episode_range.is_empty()
                    && id.hydration == seiton_matching::Hydration::Main
                {
                    id.file
                        .parsed
                        .episode_range
                        .iter()
                        .filter_map(|n| seiton_matching::string_to_int(n))
                        .filter(|n| *n > 0)
                        .map(|n| n as u32)
                        .collect()
                } else if id.kind == FileKind::Main && id.episode > 0 {
                    vec![id.episode as u32]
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
                let r = &self.settings.recognition;
                let ahead = match r.episode_ahead {
                    EpisodeAhead::Allow => AheadPolicy::Allow,
                    EpisodeAhead::Confirm => AheadPolicy::Confirm,
                    EpisodeAhead::Ignore => AheadPolicy::Ignore,
                };
                let entry = self.row(id.media_id).map(|r| r.entry.clone());
                let decision = if id.kind != FileKind::Main {
                    // OP/ED/specials never update the list (DET-06).
                    Decision::Deny(seiton_player::DenyReason::InvalidEpisode)
                } else {
                    decide(
                        &ep,
                        entry.as_ref(),
                        r.ignore_outside_library,
                        ahead,
                        r.ask_confirmation,
                    )
                };
                self.now.recognized = Some(Recognized {
                    anime_id: id.media_id,
                    title,
                    number: ep.watched_number().unwrap_or(0),
                    total,
                });
                let config = self.session_config();
                self.now.session.set_config(config);
                let out = self.now.session.start(ep, decision);
                self.handle_outputs(out, cx);
                self.ensure_ticker(cx);
            }
            Err(NotIdentified::NoMatch(_)) => {
                self.now.session.clear();
                self.now.recognized = None;
                let name = path
                    .as_deref()
                    .and_then(|p| std::path::Path::new(p).file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .or(title)
                    .unwrap_or_default();
                // SHELL-04: tell the user once per file when they are not looking at Seiton.
                if !self.window_active && self.now.unrecognized.as_deref() != Some(name.as_str()) {
                    seiton_platform::shell::notify(
                        "Not recognized",
                        &format!("{name} is not matched to an anime on your list."),
                    );
                }
                self.now.unrecognized = Some(name.into());
            }
            Err(_) => {
                self.now.session.clear();
                self.now.recognized = None;
                self.now.unrecognized = None;
            }
        }
    }

    /// One tick per second while something is being tracked (no timer otherwise).
    fn ensure_ticker(&mut self, cx: &mut Context<Self>) {
        if self.now.ticking {
            return;
        }
        self.now.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep = this
                    .update(cx, |s, cx| {
                        let active = matches!(
                            s.now.session.phase(),
                            Phase::Countdown { .. } | Phase::Confirming(_) | Phase::WaitingForClose
                        );
                        if !active {
                            s.now.ticking = false;
                            return false;
                        }
                        let out = s.now.session.tick();
                        s.handle_outputs(out, cx);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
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

    /// NP-06: write the episode; anime not on the list are added first (Watching).
    fn commit_episode(&mut self, anime_id: AnimeId, number: u32, cx: &mut Context<Self>) {
        if self.row(anime_id).is_none() {
            let anime = self.services.store.get_anime(anime_id).ok().flatten();
            if let Some(a) = anime {
                self.add_to_list(&a, ListStatus::Current, cx);
            }
        }
        self.set_episode(anime_id, number, cx);
        let title = self
            .row(anime_id)
            .map_or_else(|| format!("#{anime_id}"), |r| r.title.to_string());
        self.flash(format!("Updated {title} to episode {number}"), false);
    }

    /// "Update now" / "Update to N".
    pub fn accept_update(&mut self, cx: &mut Context<Self>) {
        let out = self.now.session.accept();
        self.handle_outputs(out, cx);
        cx.notify();
    }

    /// "Cancel" / "Ignore".
    pub fn cancel_update(&mut self, cx: &mut Context<Self>) {
        self.now.session.cancel();
        cx.notify();
    }

    /// MEDIA-04 / MATCH-11: the unrecognized media is `anime`; its title becomes a user synonym.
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
                let _ = self.services.store.set_anime_user(anime, &u);
            }
        }
        self.reload_list();
        self.recognize(path, title, cx);
        cx.notify();
    }

    // ---- library ------------------------------------------------------------------------------

    /// Rebuild the episode index in the background (LIBR-02/03), fetching missing mappings and
    /// tree nodes first when online.
    pub fn rebuild_library(&mut self, cx: &mut Context<Self>) {
        let folders: Vec<PathBuf> = self.settings.library.folders.clone();
        if folders.is_empty() {
            self.library = None;
            return;
        }
        if self.library_busy {
            self.library_rescan = true;
            return;
        }
        self.library_busy = true;
        let rec = self.recognition();
        let store = self.services.store.clone();
        let sync = self.services.sync.clone();
        let online = self.connectivity != seiton_sync::Connectivity::Offline;
        let task = gpui_tokio::Tokio::spawn(cx, async move {
            let (paths, files) = {
                let folders = folders.clone();
                let container = rec.container.clone();
                tokio::task::spawn_blocking(move || {
                    let paths = seiton_library::discover(&folders, &ScanOptions::default());
                    let files = seiton_library::prepare(&paths, &folders, &container);
                    (paths, files)
                })
                .await
                .unwrap_or_default()
            };
            let mut data = rec.data.clone();
            if online {
                let missing = seiton_library::missing_data(&files, &rec.container, &data);
                for id in &missing.anime {
                    let _ = sync.refresh_anime(*id).await;
                }
                for id in &missing.mappings {
                    let _ = sync.mapping(*id).await;
                }
                if !missing.anime.is_empty() || !missing.mappings.is_empty() {
                    let store = store.clone();
                    if let Ok(d) =
                        tokio::task::spawn_blocking(move || StoreEpisodeData::load(&store)).await
                    {
                        data = Arc::new(d);
                    }
                }
            }
            let container = rec.container.clone();
            let count = paths.len();
            let index = tokio::task::spawn_blocking(move || {
                LibraryIndex::hydrate(files, &container, &*data)
            })
            .await
            .unwrap_or_default();
            (index, count)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.library_busy = false;
                if let Ok((index, count)) = result {
                    s.flash(
                        format!(
                            "Library scanned: {} of {count} files recognized",
                            index.files().len()
                        ),
                        false,
                    );
                    s.library = Some(Arc::new(index));
                    s.recognition_cache = None;
                }
                if std::mem::take(&mut s.library_rescan) {
                    s.rebuild_library(cx);
                }
                cx.notify();
            });
        })
        .detach();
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
        }
        cx.notify();
    }

    /// Remove a library folder and rescan (clears the index when none are left).
    pub fn remove_library_folder(&mut self, folder: &std::path::Path, cx: &mut Context<Self>) {
        self.settings.library.folders.retain(|f| f != folder);
        self.save_settings();
        if self.settings.library.folders.is_empty() {
            self.library = None;
            self.recognition_cache = None;
        } else {
            self.rebuild_library(cx);
        }
        cx.notify();
    }

    /// LIBR-04: play the next episode with mpv.
    pub fn play_next(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        let Some(index) = self.library.clone() else {
            if self.settings.library.folders.is_empty() {
                self.flash("Add a library folder in Settings to play episodes.", false);
            } else {
                self.flash("Scanning the library...", false);
                self.rebuild_library(cx);
            }
            cx.notify();
            return;
        };
        let entry = self.row(id).map(|r| r.entry.clone());
        let total = self.row(id).and_then(|r| r.anime.total_episodes());
        let n = seiton_library::next_episode_number(entry.as_ref(), total);
        match index.find_episode(id, n) {
            Some(path) => {
                let m = &self.settings.mpv;
                let cfg = seiton_player::LaunchConfig {
                    executable: m.path.clone(),
                    ipc_name: m.ipc_name.clone(),
                    extra_args: m.extra_args.clone(),
                };
                match seiton_player::launch::play(&cfg, path) {
                    Ok(()) => self.flash(format!("Playing episode {n}"), false),
                    Err(e) => self.flash(format!("Could not start mpv: {e}"), true),
                }
            }
            None => self.flash(format!("Could not find episode #{n}"), true),
        }
        cx.notify();
    }

    /// Folder of an anime: the user setting, else where its files are.
    pub fn anime_folder(&self, id: AnimeId) -> Option<PathBuf> {
        self.user
            .get(&id)
            .map(|u| u.folder.trim())
            .filter(|f| !f.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.exists())
            .or_else(|| self.library.as_ref().and_then(|l| l.folder_of(id)))
    }

    pub fn open_folder(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        match self.anime_folder(id) {
            Some(p) => {
                if let Err(e) = seiton_platform::shell::open_path(&p) {
                    self.flash(format!("Could not open the folder: {e}"), true);
                }
            }
            None => self.flash("No folder found for this anime.", false),
        }
        cx.notify();
    }

    /// Tray tooltip and badge (NP-14).
    pub fn update_tray(&mut self) {
        let (tip, badge) = match (&self.now.recognized, &self.now.unrecognized) {
            (Some(r), _) => (
                format!("Watching: {} #{}", r.title, r.number),
                seiton_platform::tray::TrayBadge::Recognized,
            ),
            (None, Some(t)) => (
                format!("Unrecognized: {t}"),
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

/// Spawn the mpv watcher and feed its events into the state.
pub fn start_player(state: &gpui::Entity<AppState>, cx: &mut gpui::App) {
    let (name, poll) = {
        let s = state.read(cx);
        (
            s.settings.mpv.ipc_name.clone(),
            s.settings.recognition.poll_interval(),
        )
    };
    let (tx, rx) = async_channel::unbounded();
    gpui_tokio::Tokio::handle(cx).spawn(seiton_player::mpv::watch(
        name,
        Duration::from_secs(u64::from(poll)),
        tx,
    ));
    let weak = state.downgrade();
    cx.spawn(async move |cx| {
        while let Ok(ev) = rx.recv().await {
            if weak.update(cx, |s, cx| s.on_player_event(ev, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
}
