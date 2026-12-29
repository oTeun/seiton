//! Library runtime (LIBR-05..08/10, MATCH-16..18, NP-10/12/13): the persistent index loaded
//! at startup, incremental scans with progress, folder watching, the periodic rescan, the
//! play commands (random anime, next of last watched) and file actions. Methods on
//! `AppState`; the pages call them.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, SharedString};
use seiton_core::{AnimeId, ListStatus};
use seiton_library::pick::{self, RandomCandidate, Rng};
use seiton_library::rules::CompiledRules;
use seiton_library::scan::{self, ScanStage};
use seiton_library::watch::FolderWatcher;
use seiton_library::{LibraryIndex, ScanOptions, StoreEpisodeData};
use seiton_matching::MatchMedia;
use seiton_store::FileAction;

use crate::state::{AppState, OrLog};

/// How long the folders must be quiet before a watcher rescan, and the longest wait.
const WATCH_QUIET: Duration = Duration::from_secs(5);
const WATCH_MAX_WAIT: Duration = Duration::from_secs(60);
/// How long the list must be quiet before files are matched against it again (#430).
const LIST_QUIET: Duration = Duration::from_secs(5);
/// kv: the candidates the stored matches were made with.
const CANDIDATES_KEY: &str = "library.candidates";
/// Time between periodic rescans (LIBR-05).
const RESCAN_EVERY: Duration = Duration::from_secs(30 * 60);

/// Library state that is not the index itself.
#[derive(Default)]
pub struct LibraryRuntime {
    /// Stage of the running scan (status line and Library page).
    pub progress: Option<ScanStage>,
    /// Which library folders are connected, as last checked (#258).
    pub folders: crate::library_folders::FolderChecks,
    /// Invalid matching/episode rules of the last scan (MATCH-17).
    pub rule_errors: Vec<String>,
    /// A full rescan was requested while a scan was running.
    full_pending: bool,
    /// Whether the queued scan was triggered by the user.
    manual_pending: bool,
    watcher: Option<FolderWatcher>,
    periodic: bool,
    /// [`AppState::candidate_key`] of the last scan.
    scanned_for: u64,
    /// Wakes the task that matches files again when the list changes (#430).
    list_changed: Option<async_channel::Sender<()>>,
    /// Media a recognition notification was shown for (once per file, NP-13).
    pub notified: Option<String>,
}

impl AppState {
    fn scan_options(&self) -> ScanOptions {
        ScanOptions {
            min_file_size: self.settings.library.min_file_size(),
            ..Default::default()
        }
    }

    /// Startup (LIBR-05): load the stored index so play next works at once, then scan for
    /// changes made while Seiton was closed, watch the folders and start the periodic rescan.
    pub fn start_library(&mut self, cx: &mut Context<Self>) {
        let store = self.services.store.clone();
        let load = gpui_tokio::Tokio::spawn(cx, async move {
            tokio::task::spawn_blocking(move || {
                LibraryIndex::from_rows(
                    store.local_files().or_log("the library files"),
                    store.local_dirs().or_log("the library folders"),
                )
            })
            .await
            .unwrap_or_default()
        });
        self.match_again_on_list_changes(cx);
        cx.spawn(async move |this, cx| {
            let index = load.await.unwrap_or_default();
            let _ = this.update(cx, |s, cx| {
                if s.library().is_none() && !index.rows().is_empty() {
                    s.set_library(Some(Arc::new(index)));
                }
                s.scan_library(false, false, cx);
                s.restart_watcher(cx);
                s.start_periodic_scan(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// #430: match the files again when anime, titles or synonyms on the list changed. Quick
    /// changes (a first sync, a bulk edit) end in one scan.
    fn match_again_on_list_changes(&mut self, cx: &mut Context<Self>) {
        let (tx, rx) = async_channel::bounded::<()>(1);
        self.lib.list_changed = Some(tx);
        cx.spawn(async move |this, cx| {
            while rx.recv().await.is_ok() {
                loop {
                    cx.background_executor().timer(LIST_QUIET).await;
                    if rx.try_recv().is_err() {
                        break;
                    }
                }
                let ok = this.update(cx, |s, cx| {
                    if s.library().is_some() && s.lib.scanned_for != s.candidate_key() {
                        s.scan_library(false, false, cx);
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// `rows` changed; see [`Self::match_again_on_list_changes`].
    pub(crate) fn library_list_changed(&self) {
        if let Some(tx) = &self.lib.list_changed {
            let _ = tx.try_send(());
        }
    }

    /// What the list says about recognition, as one number: cheap enough to compare after every
    /// edit, where building the candidates is not. The scan itself decides with their
    /// fingerprint.
    fn candidate_key(&self) -> u64 {
        let one = |id: AnimeId, f: &dyn Fn(&mut DefaultHasher)| {
            let mut h = DefaultHasher::new();
            id.hash(&mut h);
            f(&mut h);
            h.finish()
        };
        let list = self.rows.iter().map(|r| {
            let a = &r.anime;
            one(a.id, &|h| {
                let t = &a.titles;
                (&t.romaji, &t.english, &t.native, &t.user_preferred).hash(h);
                (&a.synonyms, a.episodes, a.start_date.year).hash(h);
                a.format.map(|f| f as u8).hash(h);
                a.relations.iter().for_each(|r| r.id.hash(h));
            })
        });
        let titled = self.user.iter().filter(|(_, u)| !u.synonyms.is_empty());
        let user = titled.map(|(id, u)| one(*id, &|h| u.synonyms.hash(h)));
        list.chain(user).fold(0, u64::wrapping_add)
    }

    /// Re-read the index from the store (after a file action).
    pub fn reload_library_index(&mut self) {
        let store = &self.services.store;
        let index = LibraryIndex::from_rows(
            store.local_files().or_log("the library files"),
            store.local_dirs().or_log("the library folders"),
        );
        self.set_library(Some(Arc::new(index)));
        self.data_version += 1;
    }

    /// Scan the library: changed files only, or every file with `full` (LIBR-05). Locked
    /// and ignored files are kept; files of unavailable folders are shelved.
    pub fn scan_library(&mut self, full: bool, manual: bool, cx: &mut Context<Self>) {
        let folders: Vec<PathBuf> = self.settings.library.folders.clone();
        if folders.is_empty() {
            self.set_library(None);
            self.lib.progress = None;
            let cleared = self.services.store.local_files_retain_roots(&[]);
            self.report(cleared, "clear the library", cx);
            return;
        }
        // Folders may have been added, and a new scan may shelve or bring back files.
        self.check_library_folders(cx);
        if self.library_busy {
            self.library_rescan = true;
            self.lib.full_pending |= full;
            self.lib.manual_pending |= manual;
            return;
        }
        self.library_busy = true;
        self.lib.scanned_for = self.candidate_key();
        self.lib.progress = Some(ScanStage::Discovering);
        let (rules, errors) = CompiledRules::compile(
            &self.settings.library.match_rules,
            &self.settings.library.hydration_rules,
        );
        self.lib.rule_errors = errors;
        let rules = Arc::new(rules);
        let mut opts = self.scan_options();
        let torrents = self.services.torrents.clone();
        let rec = self.recognition();
        // Nothing to match against (logged out, or the list is not read yet): keep the matches.
        let has_list = !self.rows.is_empty();
        let store = self.services.store.clone();
        let sync = self.services.sync.clone();
        let online = self.connectivity != seiton_sync::Connectivity::Offline;

        let (ptx, prx) = async_channel::unbounded::<ScanStage>();
        cx.spawn(async move |this, cx| {
            while let Ok(stage) = prx.recv().await {
                if this
                    .update(cx, |s, cx| {
                        if s.library_busy {
                            s.lib.progress = Some(stage);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        let task = gpui_tokio::Tokio::spawn(cx, async move {
            let roots: Vec<String> = folders
                .iter()
                .map(|f| f.to_string_lossy().into_owned())
                .collect();
            let prepared = {
                let (store, container, rules, ptx) = (
                    store.clone(),
                    rec.container.clone(),
                    rules.clone(),
                    ptx.clone(),
                );
                tokio::task::spawn_blocking(move || {
                    // Without the stored files the scan would keep rows of deleted files.
                    let existing = store
                        .local_files()
                        .map_err(|e| format!("Could not read library files: {e}"))?;
                    let mut progress = |s| {
                        let _ = ptx.try_send(s);
                    };
                    opts.unfinished = torrents.unfinished_files();
                    // #430: other candidates than the stored matches were made with.
                    let candidates = MatchMedia::fingerprint_all(container.media()).to_string();
                    let stored = store
                        .kv_get(CANDIDATES_KEY)
                        .or_log("the scanned candidates");
                    let full = full || (has_list && stored.as_ref() != Some(&candidates));
                    Ok::<_, String>(scan::prepare_scan(
                        existing,
                        &folders,
                        &opts,
                        &container,
                        &rules,
                        full,
                        &mut progress,
                    ))
                })
                .await
                .map_err(|e| format!("Library scan failed: {e}"))??
            };
            let mut data = rec.data.clone();
            if online {
                let missing = seiton_library::missing_data(prepared.files(), &rec.container, &data);
                if !missing.anime.is_empty() || !missing.mappings.is_empty() {
                    let _ = ptx.try_send(ScanStage::Fetching);
                    sync.fetch_missing(&missing.anime, &missing.mappings).await;
                    let store = store.clone();
                    if let Ok(d) =
                        tokio::task::spawn_blocking(move || StoreEpisodeData::load(&store)).await
                    {
                        data = Arc::new(d);
                    }
                }
            }
            let _ = ptx.try_send(ScanStage::Hydrating);
            let container = rec.container.clone();
            tokio::task::spawn_blocking(move || {
                let other_dirs = store
                    .local_dirs()
                    .map_err(|e| format!("Could not read library folders: {e}"))?;
                let out = scan::finish_scan(prepared, &container, &*data, &rules, other_dirs);
                let _ = ptx.try_send(ScanStage::Saving);
                store
                    .local_files_apply(&out.put, &out.remove)
                    .map_err(|e| format!("Could not save library scan: {e}"))?;
                if has_list {
                    let candidates = MatchMedia::fingerprint_all(container.media()).to_string();
                    store
                        .kv_set(CANDIDATES_KEY, &candidates)
                        .or_log("the scanned candidates");
                }
                // The files are saved: keep the new index even if the cleanup below fails.
                let saved = store
                    .local_dirs_replace(&out.scanned_roots, &out.dirs)
                    .and_then(|()| store.local_files_retain_roots(&roots));
                Ok::<_, String>((out.index, out.summary, saved))
            })
            .await
            .map_err(|e| format!("Library scan failed: {e}"))?
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.library_busy = false;
                s.lib.progress = None;
                s.check_library_folders(cx);
                match result {
                    Ok(Ok((index, summary, saved))) => {
                        if manual {
                            s.flash(summary.message(), false);
                        }
                        s.report(saved, "save library folders", cx);
                        s.set_library(Some(Arc::new(index)));
                        // Files may have moved or changed: look their thumbnails up again.
                        s.thumbs.clear();
                        s.recognition_cache = None;
                        s.data_version += 1;
                    }
                    Ok(Err(e)) => s.flash(e, true),
                    Err(e) => {
                        tracing::warn!(%e, "Library scan task failed");
                        s.flash("Library scan failed", true);
                    }
                }
                if std::mem::take(&mut s.library_rescan) {
                    let full = std::mem::take(&mut s.lib.full_pending);
                    let manual = std::mem::take(&mut s.lib.manual_pending);
                    s.scan_library(full, manual, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// LIBR-07 / SET-LIB-02: (re)start watching the library folders.
    pub fn restart_watcher(&mut self, cx: &mut Context<Self>) {
        self.lib.watcher = None;
        let folders = self.settings.library.folders.clone();
        if !self.settings.library.watch_folders || folders.is_empty() {
            return;
        }
        let (tx, rx) = async_channel::unbounded::<()>();
        match FolderWatcher::start(&folders, WATCH_QUIET, WATCH_MAX_WAIT, move || {
            let _ = tx.try_send(());
        }) {
            Ok(w) => self.lib.watcher = Some(w),
            Err(e) => {
                tracing::warn!("folder watching unavailable: {e}");
                return;
            }
        }
        // Ends when the watcher (and with it the sender) is dropped.
        cx.spawn(async move |this, cx| {
            while rx.recv().await.is_ok() {
                if this
                    .update(cx, |s, cx| s.scan_library(false, false, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// LIBR-05: rescan every [`RESCAN_EVERY`].
    fn start_periodic_scan(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.lib.periodic, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RESCAN_EVERY).await;
                let ok = this.update(cx, |s, cx| s.scan_library(false, false, cx));
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    // ---- play commands (LIBR-04/06) -----------------------------------------------------

    fn index_or_scan(&mut self, cx: &mut Context<Self>) -> Option<Arc<LibraryIndex>> {
        if let Some(i) = self.library().cloned() {
            return Some(i);
        }
        if self.settings.library.folders.is_empty() {
            self.flash("Add a library folder to play episodes.", false);
        } else {
            self.flash("Scanning library\u{2026}", false);
            self.scan_library(false, false, cx);
        }
        cx.notify();
        None
    }

    /// Play episode `n` of `id` with mpv, where it stopped last time (#146).
    pub fn play_episode(&mut self, id: AnimeId, n: u32, cx: &mut Context<Self>) {
        self.play_episode_from(id, n, true, cx);
    }

    /// Play episode `n` of `id`; `resume`: from its saved position when there is one.
    pub fn play_episode_from(&mut self, id: AnimeId, n: u32, resume: bool, cx: &mut Context<Self>) {
        // Check local library first; if missing and streaming is enabled, play an active built-in
        // download directly over the local Range stream (#399, #412).
        let local = self.library().and_then(|index| {
            let path = index.find_episode(id, n)?;
            let size = index.row(path).map_or(0, |r| r.size);
            Some((path.to_path_buf(), size))
        });
        if let Some((path, size)) = local {
            // Stop any prior stream so old segments / "Too slow" state never bleed onto a local file.
            // The epoch drops a search or stream that is still opening.
            self.builtin.playback_epoch += 1;
            self.stop_active_stream();
            let start = if resume {
                self.resume_start(id, n, size)
            } else {
                None
            };
            if self.uses_builtin_player() {
                self.open_in_builtin(id, path, start, cx);
            } else {
                self.open_in_mpv(
                    path,
                    start,
                    format!("{} \u{b7} Ep {n}", self.display_title(id)),
                    cx,
                );
            }
            cx.notify();
            return;
        }

        if cfg!(feature = "stream-playback") {
            if let Some(dl) = self.services.torrents.downloading_episode(id, n) {
                let start = if resume {
                    self.resume_start(id, n, dl.file_size)
                } else {
                    None
                };
                self.play_downloading_episode(id, n, dl, start, cx);
                cx.notify();
                return;
            }
            // #400: Play an episode that is not downloaded yet.
            let upcoming = self.anime(id).is_some_and(|a| {
                matches!(
                    seiton_core::episodes::airing(a, n, None, Self::today()),
                    seiton_core::episodes::Airing::Upcoming { .. }
                )
            });
            if upcoming {
                return;
            }
            if self.connectivity == seiton_sync::Connectivity::Offline {
                self.flash("Offline", true);
                cx.notify();
                return;
            }
            let start = if resume {
                self.resume_position(id, n).map(|p| p.position_secs)
            } else {
                None
            };
            self.stream_undownloaded_episode(id, n, start, cx);
            cx.notify();
            return;
        }

        if self.index_or_scan(cx).is_some() {
            self.flash(format!("Episode {n} not found"), true);
        }
        cx.notify();
    }

    /// Whether episode `n`, not in the library, can be played while it downloads (#400).
    pub fn can_stream(&self, id: AnimeId, n: u32) -> bool {
        let Some(anime) = self.anime(id) else {
            return false;
        };
        cfg!(feature = "stream-playback")
            && self.torrent.settings.download.client == seiton_torrent::ClientKind::Builtin
            && self.connectivity != seiton_sync::Connectivity::Offline
            && anime.total_episodes().is_none_or(|total| n <= total)
            && !self.owned_episodes(id).contains(&n)
            && !matches!(
                seiton_core::episodes::airing(anime, n, None, Self::today()),
                seiton_core::episodes::Airing::Upcoming { .. }
            )
    }

    /// Open the file `path` (`name`, for the message) in the mpv that is running, else in a new
    /// one (#431): Seiton follows a single mpv.
    pub(crate) fn open_in_mpv(
        &mut self,
        path: PathBuf,
        start: Option<f64>,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let m = &self.settings.mpv;
        let cfg = seiton_player::LaunchConfig {
            executable: m.path.clone(),
            ipc_name: m.ipc_name.clone(),
            extra_args: m.extra_args.clone(),
        };
        let (done, taken) = tokio::sync::oneshot::channel();
        self.player_command(seiton_player::PlayerCommand::Load(seiton_player::Load {
            path: path.to_string_lossy().into_owned(),
            start: seiton_player::launch::start_position(&cfg, start),
            done,
        }));
        self.now.started = Some(path.clone());
        self.now.countdown.reset();
        cx.spawn(async move |this, cx| {
            let running = taken.await == Ok(true);
            let opened = if running {
                Ok(())
            } else {
                seiton_player::launch::play(&cfg, &path, start)
            };
            let _ = this.update(cx, |s, cx| {
                if !running && opened.is_ok() {
                    s.player_command(seiton_player::PlayerCommand::Launched);
                }
                match opened {
                    Ok(()) => {
                        let text = match start {
                            Some(at) => {
                                format!("Resuming {name} at {}", seiton_player::resume::clock(at))
                            }
                            None => format!("Playing {name}"),
                        };
                        s.flash(text, false);
                    }
                    Err(e) => {
                        s.now.started = None;
                        // #291: point at the setup helper, which finds or installs mpv.
                        s.flash_with_action(
                            if e.kind() == std::io::ErrorKind::NotFound {
                                "Seiton could not find mpv, which it needs to play episodes."
                                    .to_string()
                            } else {
                                format!("Could not start mpv: {e}")
                            },
                            "Set up mpv",
                            crate::state::ToastActionKind::SetupHelper(
                                crate::setup_helper::Tool::Mpv,
                            ),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The saved position of episode `n` (#146), while it is not watched yet.
    pub fn resume_position(&self, id: AnimeId, n: u32) -> Option<seiton_store::EpisodePosition> {
        if !self.settings.mpv.resume {
            return None;
        }
        let progress = self.row(id).map_or(0, |r| r.entry.progress);
        self.positions
            .get(&(id, n))
            .filter(|_| n > progress)
            .copied()
    }

    /// Where playing episode `n` from the library would resume; `None` when it starts from the
    /// beginning.
    pub fn resumes_at(&self, id: AnimeId, n: u32) -> Option<f64> {
        self.resume_position(id, n)?;
        let index = self.library()?;
        let path = index.find_episode(id, n)?;
        self.resume_start(id, n, index.row(path).map_or(0, |r| r.size))
    }

    /// "Resume episode 9" where playing it would resume, else "Play episode 9".
    pub fn play_label(&self, id: AnimeId, n: u32) -> String {
        let verb = if self.resumes_at(id, n).is_some() {
            "Resume"
        } else {
            "Play"
        };
        format!("{verb} episode {n}")
    }

    /// "11 min left" of episode `n` where playing it would resume.
    pub fn time_left(&self, id: AnimeId, n: u32) -> Option<String> {
        self.resumes_at(id, n)?;
        let p = self.resume_position(id, n)?;
        let left = seiton_player::resume::minutes_left(p.position_secs, p.duration_secs)?;
        Some(format!(
            "{} left",
            seiton_core::format::format_duration_minutes(left, "")
        ))
    }

    /// Where to start episode `n`, a file of `size` bytes (0 = unknown), to resume it.
    fn resume_start(&self, id: AnimeId, n: u32, size: u64) -> Option<f64> {
        let p = self.resume_position(id, n)?;
        seiton_player::resume::start_at(p.position_secs, p.file_size, size)
    }

    /// Episodes of `id` in the library.
    pub fn available_episodes(&self, id: AnimeId) -> Vec<u32> {
        self.library().map_or_else(Vec::new, |l| l.available(id))
    }

    /// Episodes of `id` in the library, those on a disconnected drive too (#432).
    pub fn owned_episodes(&self, id: AnimeId) -> Vec<u32> {
        let away = self.library().map_or_else(Vec::new, |l| l.away(id));
        [self.available_episodes(id), away].concat()
    }

    /// "Play random anime" (Ctrl+R): its next episode.
    pub fn play_random_anime(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.index_or_scan(cx) else {
            return;
        };
        let candidates: Vec<RandomCandidate> = self
            .rows
            .iter()
            .map(|r| RandomCandidate {
                id: r.anime.id,
                status: r.entry.status,
                next_available: seiton_library::availability::next_available(
                    &r.entry,
                    r.anime.total_episodes(),
                    index.episodes(r.anime.id),
                ),
            })
            .collect();
        match pick::random_anime(&candidates, &mut Rng::from_time()) {
            Some(id) => self.play_next(id, cx),
            None => self.flash("No playable next episodes", false),
        }
        cx.notify();
    }

    /// "Play next episode of the last watched anime".
    pub fn play_next_of_last_watched(&mut self, cx: &mut Context<Self>) {
        let recent = self
            .services
            .store
            .history_recent_anime(20)
            .or_log("the watch history");
        match recent.into_iter().find(|id| {
            self.row(*id)
                .is_some_and(|r| !matches!(r.entry.status, ListStatus::Dropped))
        }) {
            Some(id) => self.play_next(id, cx),
            None => {
                self.flash("No recently watched anime", false);
                cx.notify();
            }
        }
    }

    // ---- file actions (MATCH-16, LIBR-08) -------------------------------------------------

    pub fn file_action(&mut self, path: &Path, action: FileAction, cx: &mut Context<Self>) {
        let p = path.to_string_lossy().into_owned();
        match self.services.store.local_file_action(&p, action) {
            Ok(true) => {
                self.library_rows_changed();
                if matches!(action, FileAction::Unmatch | FileAction::Unignore) {
                    self.scan_library(false, false, cx);
                }
                // What is playing goes by the library (MATCH-12).
                if matches!(action, FileAction::Ignore) {
                    self.recognize_again(&p, cx);
                }
            }
            Ok(false) => self.flash("Action unavailable for this file", false),
            Err(e) => self.flash(format!("Could not update file: {e}"), true),
        }
        cx.notify();
    }

    /// #241 "Match...": the file at `path` is episode `episode` of `id` (`title`, for
    /// the message). The match is locked, so scans keep it; Unmatch hands the file back to the
    /// matcher.
    pub fn match_file(
        &mut self,
        path: &Path,
        id: AnimeId,
        episode: u32,
        title: SharedString,
        cx: &mut Context<Self>,
    ) {
        let p = path.to_string_lossy();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        match self.store_match(&p, id, seiton_matching::episodes_of(&name, episode)) {
            Ok(true) => {
                self.flash(format!("Matched to {title} \u{b7} Ep {episode}"), false);
                self.recognize_again(&p, cx);
            }
            Ok(false) => self.flash("File is no longer in library", false),
            Err(e) => self.flash(format!("Could not match file: {e}"), true),
        }
        cx.notify();
    }

    /// The file at `path` is episodes `first..=episode` of `id`, because the user said so. False
    /// when the library no longer has it.
    pub(crate) fn store_match(
        &mut self,
        path: &str,
        id: AnimeId,
        (first, episode): (u32, u32),
    ) -> seiton_store::Result<bool> {
        let first = (first < episode).then_some(first);
        let store = &self.services.store;
        let saved = store.local_file_set_episodes(path, Some(id), first, Some(episode))?;
        if saved {
            self.library_rows_changed();
        }
        Ok(saved)
    }

    /// The user changed stored files: show them now. A scan that is running read the files
    /// before the change (the store keeps it, but the scan's index will not have it), so it is
    /// followed by another one.
    pub(crate) fn library_rows_changed(&mut self) {
        self.reload_library_index();
        self.recognition_cache = None;
        if self.library_busy {
            self.library_rescan = true;
        }
    }

    /// Put completed video files of a Seiton download straight into the library when their anime
    /// and episode are certain (no scan wait, even when folder watching is off). Files that are
    /// inside a library folder but ambiguous/mismatched fall back to an immediate scan; files
    /// outside the library are left alone.
    pub(crate) fn register_completed_download(
        &mut self,
        media_id: AnimeId,
        download_episodes: Vec<u32>,
        files: Vec<PathBuf>,
        destination: Option<PathBuf>,
        single_file_download: bool,
        cx: &mut Context<Self>,
    ) {
        let roots = self.settings.library.folders.clone();
        if roots.is_empty() {
            return;
        }
        let store = self.services.store.clone();
        let torrents = self.services.torrents.clone();
        let rec = self.recognition();
        let now = Self::now();

        let task = gpui_tokio::Tokio::spawn(cx, async move {
            tokio::task::spawn_blocking(move || {
                let unfinished: std::collections::HashSet<String> = torrents
                    .unfinished_files()
                    .into_iter()
                    .map(|p| seiton_matching::normalize_path(&p))
                    .collect();
                let mut completed = Vec::new();
                for path in files {
                    if !path.is_file() {
                        continue;
                    }
                    let norm = seiton_matching::normalize_path(&path.to_string_lossy());
                    if unfinished.contains(&norm) {
                        continue;
                    }
                    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    if !seiton_matching::is_video_file(name) {
                        continue;
                    }
                    let Ok(meta) = std::fs::metadata(&path) else {
                        continue;
                    };
                    let mtime = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_secs() as i64);
                    completed.push(seiton_library::direct::CompletedFile {
                        path,
                        size: meta.len(),
                        mtime,
                    });
                }

                if completed.is_empty() {
                    let in_or_at_root = |d: &Path| {
                        seiton_library::is_inside_library(d, &roots)
                            || roots.iter().any(|r| {
                                seiton_matching::normalize_path(&d.to_string_lossy())
                                    .trim_end_matches('/')
                                    == seiton_matching::normalize_path(&r.to_string_lossy())
                                        .trim_end_matches('/')
                            })
                    };
                    let scan_remote = destination.as_deref().is_some_and(in_or_at_root);
                    return (Vec::new(), scan_remote);
                }

                let anime = rec
                    .container
                    .media()
                    .iter()
                    .find(|m| m.id == media_id)
                    .cloned()
                    .or_else(|| {
                        let a = store.get_anime(media_id).ok()??;
                        let user = store.get_anime_user(media_id).ok().flatten();
                        Some(MatchMedia::from_anime(&a, user.as_ref(), now))
                    });
                let Some(anime) = anime else {
                    let any_inside = completed
                        .iter()
                        .any(|f| seiton_library::is_inside_library(&f.path, &roots));
                    return (Vec::new(), any_inside);
                };

                let outcomes = seiton_library::direct::plan_direct_files(
                    &completed,
                    single_file_download,
                    media_id,
                    &download_episodes,
                    &anime,
                    &rec.container,
                    &*rec.data,
                    &roots,
                );
                seiton_library::direct::apply_direct_outcomes(&store, &completed, outcomes)
            })
            .await
            .unwrap_or_default()
        });

        cx.spawn(async move |this, cx| {
            let Ok((eps, needs_scan)) = task.await else {
                return;
            };
            let _ = this.update(cx, |s, cx| {
                if !eps.is_empty() {
                    s.thumbs.forget_episodes(media_id, &eps);
                    s.library_rows_changed();
                    cx.notify();
                }
                if needs_scan {
                    s.scan_library(false, false, cx);
                }
            });
        })
        .detach();
    }

    /// Resolve completed files of a qBittorrent or Transmission transfer off the UI thread and
    /// register them directly in the library (or scan immediately if remote inside library).
    pub(crate) fn on_transfer_completed(
        &mut self,
        client: seiton_torrent::ClientKind,
        job: seiton_torrent::download::DownloadRequest,
        transfer: seiton_torrent::clients::ClientTorrent,
        cx: &mut Context<Self>,
    ) {
        let Some(media_id) = job.media_id else {
            return;
        };
        let roots = self.settings.library.folders.clone();
        if roots.is_empty() {
            return;
        }
        let svc = self.services.torrents.clone();
        let download_episodes = job.episodes_list();
        let destination = (!transfer.content_path.is_empty())
            .then(|| PathBuf::from(&transfer.content_path))
            .or_else(|| job.destination.clone());
        let content = PathBuf::from(&transfer.content_path);
        let hash = transfer.hash.clone();

        let task = gpui_tokio::Tokio::spawn(cx, async move {
            let client_files = if content.is_dir() {
                svc.client_files(client, hash).await.unwrap_or_default()
            } else {
                Vec::new()
            };
            tokio::task::spawn_blocking(move || {
                if content.is_file() {
                    return (vec![content], true);
                }
                if content.is_dir() {
                    let mut paths = Vec::new();
                    let parent = content.parent();
                    let dir_name = content.file_name();
                    for cf in &client_files {
                        let rel = Path::new(&cf.path);
                        let p_in = content.join(rel);
                        let candidate = if p_in.is_file() {
                            Some(p_in)
                        } else if let (Some(parent), Some(dir_name)) = (parent, dir_name)
                            && rel
                                .components()
                                .next()
                                .is_some_and(|c| c.as_os_str() == dir_name)
                        {
                            let p_up = parent.join(rel);
                            p_up.is_file().then_some(p_up)
                        } else {
                            None
                        };
                        if let Some(p) = candidate
                            && p.file_name()
                                .and_then(|n| n.to_str())
                                .is_some_and(seiton_matching::is_video_file)
                        {
                            paths.push(p);
                        }
                    }
                    // Never walk `content` when the client named no files: without a root folder,
                    // qBittorrent reports the download folder itself as `content_path`. Returning
                    // empty falls back to a normal library scan when inside the library.
                    paths.sort();
                    paths.dedup();
                    let single = paths.len() == 1;
                    return (paths, single);
                }
                (Vec::new(), false)
            })
            .await
            .unwrap_or_default()
        });

        cx.spawn(async move |this, cx| {
            let Ok((files, single)) = task.await else {
                return;
            };
            let _ = this.update(cx, |s, cx| {
                s.register_completed_download(
                    media_id,
                    download_episodes,
                    files,
                    destination,
                    single,
                    cx,
                );
            });
        })
        .detach();
    }

    /// LIBR-08 rename (F2). Returns the new path.
    pub fn rename_file(
        &mut self,
        path: &Path,
        new_name: &str,
        cx: &mut Context<Self>,
    ) -> Option<PathBuf> {
        let result = seiton_library::files::rename_file(path, new_name);
        let out = match result {
            Ok(to) => {
                let _ = self
                    .services
                    .store
                    .local_file_rename(&path.to_string_lossy(), &to.to_string_lossy());
                self.reload_library_index();
                // The new name may match differently.
                self.scan_library(false, false, cx);
                Some(to)
            }
            Err(e) => {
                self.flash(e, true);
                None
            }
        };
        cx.notify();
        out
    }

    /// LIBR-08: move to the recycle bin.
    pub fn trash_file(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        if self.stop_watching_below(path, cx) {
            let path = path.to_path_buf();
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(crate::playing::FILE_CLOSES)
                    .await;
                let _ = this.update(cx, |s, cx| s.trash_file(&path, cx));
            })
            .detach();
            return true;
        }
        let ok = match seiton_library::files::trash_path(path) {
            Ok(()) => {
                let _ = self
                    .services
                    .store
                    .local_file_delete(&path.to_string_lossy());
                self.reload_library_index();
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| path.display().to_string());
                let bin = if cfg!(windows) {
                    "the Recycle Bin"
                } else {
                    "Trash"
                };
                self.flash(format!("Moved {name} to {bin}"), false);
                true
            }
            Err(e) => {
                self.flash(e, true);
                false
            }
        };
        cx.notify();
        ok
    }

    // ---- recognition extras (NP-10/12/13) -------------------------------------------------

    /// NP-12: best candidates for the unrecognized media, with scores.
    pub fn unrecognized_candidates(&mut self, limit: usize) -> Vec<(AnimeId, SharedString, f64)> {
        let Some((path, title)) = self.now.media.clone() else {
            return Vec::new();
        };
        let rec = self.recognition();
        let roots: Vec<String> = self
            .settings
            .library
            .folders
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let lf = match (path.as_deref(), title.as_deref()) {
            (Some(p), _) if !p.contains("://") => seiton_matching::LocalFile::new(p, &roots),
            (_, Some(t)) => seiton_matching::LocalFile::from_parts(t, t, &[] as &[&str]),
            _ => return Vec::new(),
        };
        seiton_matching::Matcher::new(&rec.container)
            .candidates(&lf, limit)
            .into_iter()
            .map(|(id, score)| {
                let title = self
                    .row(id)
                    .map(|r| r.title.clone())
                    .or_else(|| rec.data.anime(id).map(|a| self.title_of(a)))
                    .unwrap_or_else(|| format!("#{id}").into());
                (id, title, score)
            })
            .collect()
    }

    /// NP-12 "Search for more": the parsed title of the unrecognized media.
    pub fn unrecognized_query(&self) -> Option<String> {
        let (path, title) = self.now.media.clone()?;
        let name = path
            .as_deref()
            .and_then(|p| Path::new(p).file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .or(title)?;
        let t = seiton_matching::ParsedData::parse(&name).title;
        Some(if t.is_empty() { name } else { t })
    }

    /// NP-13 / SET-REC-04: notify once per file.
    pub(crate) fn recognition_feedback(&mut self, key: &str, recognized: bool, body: &str) {
        if self.lib.notified.as_deref() == Some(key) {
            return;
        }
        self.lib.notified = Some(key.to_string());
        let r = &self.settings.recognition;
        let notify = if recognized {
            r.notify_recognized
        } else {
            r.notify_not_recognized
        };
        if notify && !self.window_active {
            seiton_platform::shell::notify(
                if recognized {
                    "Now playing"
                } else {
                    "Not recognized"
                },
                body,
            );
        }
    }
}
