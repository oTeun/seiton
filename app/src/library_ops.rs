//! Library runtime (LIBR-05..08/10, MATCH-16..18, NP-10/12/13): the persistent index loaded
//! at startup, incremental scans with progress, folder watching, the periodic rescan, the
//! play commands (last / random / rewatch / random anime) and file actions. Methods on
//! `AppState`; the pages call them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, SharedString};
use seiton_core::{AnimeId, ListStatus};
use seiton_library::pick::{self, RandomCandidate, Rng};
use seiton_library::rules::CompiledRules;
use seiton_library::scan::{self, ScanStage, ScanSummary};
use seiton_library::watch::FolderWatcher;
use seiton_library::{LibraryIndex, ScanOptions, StoreEpisodeData};
use seiton_store::FileAction;

use crate::state::{AppState, OrLog, UndoKind};

/// How long the folders must be quiet before a watcher rescan, and the longest wait.
const WATCH_QUIET: Duration = Duration::from_secs(5);
const WATCH_MAX_WAIT: Duration = Duration::from_secs(60);

/// Library state that is not the index itself.
#[derive(Default)]
pub struct LibraryRuntime {
    /// Stage of the running scan (status line and Library page).
    pub progress: Option<ScanStage>,
    pub summary: Option<ScanSummary>,
    /// Which library folders are connected, as last checked (#258).
    pub folders: crate::library_folders::FolderChecks,
    /// Invalid matching/episode rules of the last scan (MATCH-17).
    pub rule_errors: Vec<String>,
    /// A full rescan was requested while a scan was running.
    full_pending: bool,
    watcher: Option<FolderWatcher>,
    periodic: bool,
    /// Anime picked for unrecognized media that are not on the list (NP-12).
    pub extra_candidates: Vec<AnimeId>,
    /// NP-10: the next commit keeps the list status.
    pub keep_status: bool,
    /// Media a recognition notification was shown for (once per file, NP-13).
    pub notified: Option<String>,
}

impl AppState {
    fn scan_options(&self) -> ScanOptions {
        ScanOptions {
            min_file_size: self.settings.library.min_file_size(),
        }
    }

    /// Startup (LIBR-05): load the stored index so play next works at once, then scan for
    /// changes when enabled, watch the folders and start the periodic rescan.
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
        cx.spawn(async move |this, cx| {
            let index = load.await.unwrap_or_default();
            let _ = this.update(cx, |s, cx| {
                if s.library().is_none() && !index.rows().is_empty() {
                    s.set_library(Some(Arc::new(index)));
                }
                if s.settings.library.scan_at_startup || s.library().is_none() {
                    s.scan_library(false, cx);
                }
                s.restart_watcher(cx);
                s.start_periodic_scan(cx);
                cx.notify();
            });
        })
        .detach();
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
    pub fn scan_library(&mut self, full: bool, cx: &mut Context<Self>) {
        let folders: Vec<PathBuf> = self.settings.library.folders.clone();
        if folders.is_empty() {
            self.set_library(None);
            self.lib.progress = None;
            let cleared = self.services.store.local_files_retain_roots(&[]);
            self.report(cleared, "clear the library index", cx);
            return;
        }
        // Folders may have been added, and a new scan may shelve or bring back files.
        self.check_library_folders(cx);
        if self.library_busy {
            self.library_rescan = true;
            self.lib.full_pending |= full;
            return;
        }
        self.library_busy = true;
        self.lib.progress = Some(ScanStage::Discovering);
        let (rules, errors) = CompiledRules::compile(
            &self.settings.library.match_rules,
            &self.settings.library.hydration_rules,
        );
        self.lib.rule_errors = errors;
        let rules = Arc::new(rules);
        let opts = self.scan_options();
        let rec = self.recognition();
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
                        .map_err(|e| format!("could not read the library files: {e}"))?;
                    let mut progress = |s| {
                        let _ = ptx.try_send(s);
                    };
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
                .map_err(|e| e.to_string())??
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
                    .map_err(|e| format!("could not read the library folders: {e}"))?;
                let out = scan::finish_scan(prepared, &container, &*data, &rules, other_dirs);
                let _ = ptx.try_send(ScanStage::Saving);
                store
                    .local_files_apply(&out.put, &out.remove)
                    .map_err(|e| e.to_string())?;
                // The files are saved: keep the new index even if the cleanup below fails.
                let saved = store
                    .local_dirs_replace(&out.scanned_roots, &out.dirs)
                    .and_then(|()| store.local_files_retain_roots(&roots));
                Ok::<_, String>((out.index, out.summary, saved))
            })
            .await
            .map_err(|e| e.to_string())?
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.library_busy = false;
                s.lib.progress = None;
                s.check_library_folders(cx);
                match result {
                    Ok(Ok((index, summary, saved))) => {
                        s.flash(summary.message(), false);
                        s.report(saved, "save the library folders", cx);
                        s.lib.summary = Some(summary);
                        s.set_library(Some(Arc::new(index)));
                        // Files may have moved or changed: look their thumbnails up again.
                        s.thumbs.clear();
                        s.recognition_cache = None;
                        s.data_version += 1;
                    }
                    Ok(Err(e)) => s.flash(format!("Library scan failed: {e}"), true),
                    Err(e) => s.flash(format!("Library scan failed: {e}"), true),
                }
                if std::mem::take(&mut s.library_rescan) {
                    let full = std::mem::take(&mut s.lib.full_pending);
                    s.scan_library(full, cx);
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
                if this.update(cx, |s, cx| s.scan_library(false, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// LIBR-05: rescan every `rescan_minutes` (re-read each round; 0 = off).
    fn start_periodic_scan(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.lib.periodic, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(mins) = this.update(cx, |s, _| s.settings.library.rescan_minutes) else {
                    break;
                };
                let wait = if mins == 0 { 10 } else { mins.max(1) };
                cx.background_executor()
                    .timer(Duration::from_secs(u64::from(wait) * 60))
                    .await;
                let ok = this.update(cx, |s, cx| {
                    if s.settings.library.rescan_minutes > 0 {
                        s.scan_library(false, cx);
                    }
                });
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
            self.flash("Scanning the library...", false);
            self.scan_library(false, cx);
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
        let Some(index) = self.index_or_scan(cx) else {
            return;
        };
        match index.find_episode(id, n) {
            Some(path) => {
                // The size the last scan saw: no disk access on the UI thread (a share can hang).
                let size = index.row(path).map_or(0, |r| r.size);
                let start = if resume {
                    self.resume_start(id, n, size)
                } else {
                    None
                };
                let m = &self.settings.mpv;
                let cfg = seiton_player::LaunchConfig {
                    executable: m.path.clone(),
                    ipc_name: m.ipc_name.clone(),
                    extra_args: m.extra_args.clone(),
                };
                match seiton_player::launch::play(&cfg, path, start) {
                    Ok(()) => match start {
                        Some(at) => self.flash(
                            format!(
                                "Resuming episode {n} at {}",
                                seiton_player::resume::clock(at)
                            ),
                            false,
                        ),
                        None => self.flash(format!("Playing episode {n}"), false),
                    },
                    Err(e) => self.flash(format!("Could not start mpv: {e}"), true),
                }
            }
            None => self.flash(format!("Could not find episode #{n}"), true),
        }
        cx.notify();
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

    /// Where to start episode `n`, a file of `size` bytes (0 = unknown), to resume it.
    fn resume_start(&self, id: AnimeId, n: u32, size: u64) -> Option<f64> {
        let p = self.resume_position(id, n)?;
        seiton_player::resume::start_at(p.position_secs, p.file_size, size)
    }

    /// Episodes of `id` in the library.
    pub fn available_episodes(&self, id: AnimeId) -> Vec<u32> {
        self.library().map_or_else(Vec::new, |l| l.available(id))
    }

    /// "Play last episode": the last watched one.
    pub fn play_last(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        let entry = self.row(id).map(|r| r.entry.clone());
        match pick::last_episode(entry.as_ref(), &self.available_episodes(id)) {
            Some(n) => self.play_episode(id, n, cx),
            None => {
                self.flash("The last watched episode is not in the library.", false);
                cx.notify();
            }
        }
    }

    /// "Play random episode", without spoilers.
    pub fn play_random_episode(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        let entry = self.row(id).map(|r| r.entry.clone());
        let avail = self.available_episodes(id);
        match pick::random_episode(entry.as_ref(), &avail, &mut Rng::from_time()) {
            Some(n) => self.play_episode(id, n, cx),
            None => {
                self.flash(
                    "No episode you have seen or will see next is available.",
                    false,
                );
                cx.notify();
            }
        }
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
            Some(id) => {
                let title = self.row(id).map(|r| r.title.clone()).unwrap_or_default();
                self.play_next(id, cx);
                self.flash(format!("Playing {title}"), false);
            }
            None => self.flash(
                "No anime on your list has its next episode available.",
                false,
            ),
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
                self.flash("Nothing watched yet.", false);
                cx.notify();
            }
        }
    }

    /// "Start new rewatch": a completed anime becomes Rewatching at 0, then episode 1 plays.
    /// It resets the progress, so it comes with Undo instead of a dialog (UI-12, UX.md 4.2).
    pub fn start_rewatch(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        let Some(entry) = self.row(id).map(|r| r.entry.clone()) else {
            return;
        };
        let Some(next) = pick::start_rewatch(&entry) else {
            self.flash("Only completed anime can be rewatched.", false);
            cx.notify();
            return;
        };
        let text = format!("Started a rewatch of {}", self.display_title(id));
        self.save_undoable(id, next, UndoKind::Status, text, cx);
        self.play_episode(id, 1, cx);
    }

    // ---- file actions (MATCH-16, LIBR-08) -------------------------------------------------

    pub fn file_action(&mut self, path: &Path, action: FileAction, cx: &mut Context<Self>) {
        let p = path.to_string_lossy().into_owned();
        match self.services.store.local_file_action(&p, action) {
            Ok(true) => {
                self.library_rows_changed();
                if matches!(action, FileAction::Unmatch | FileAction::Unignore) {
                    self.scan_library(false, cx);
                }
            }
            Ok(false) => self.flash("This file cannot be changed that way.", false),
            Err(e) => self.flash(format!("Could not update the file: {e}"), true),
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
        let saved = self
            .services
            .store
            .local_file_set_match(&p, Some(id), Some(episode));
        match saved {
            Ok(true) => {
                self.library_rows_changed();
                self.flash(format!("Matched to {title} #{episode}"), false);
                self.recognize_again(&p, cx);
            }
            Ok(false) => self.flash("File is no longer in the library", false),
            Err(e) => self.flash(format!("Could not match the file: {e}"), true),
        }
        cx.notify();
    }

    /// The user changed stored files: show them now. A scan that is running read the files
    /// before the change (the store keeps it, but the scan's index will not have it), so it is
    /// followed by another one.
    fn library_rows_changed(&mut self) {
        self.reload_library_index();
        if self.library_busy {
            self.library_rescan = true;
        }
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
                self.scan_library(false, cx);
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
                    .unwrap_or_default();
                self.flash(format!("Moved {name} to the recycle bin"), false);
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

    /// NP-10: would writing episode `n` change the list status (e.g. to Completed)?
    pub fn update_changes_status(&self, id: AnimeId, n: u32) -> bool {
        let Some(row) = self.row(id) else {
            return false;
        };
        let e = seiton_core::edit::entry_with_episode_watched(
            &row.anime,
            Some(&row.entry),
            n,
            Self::today(),
        );
        e.status != row.entry.status
    }

    /// NP-10: update but keep the current status.
    pub fn accept_update_keep_status(&mut self, cx: &mut Context<Self>) {
        self.lib.keep_status = true;
        self.accept_update(cx);
        self.lib.keep_status = false;
    }

    /// NP-10: update and stop asking for confirmation.
    pub fn accept_update_dont_ask(&mut self, cx: &mut Context<Self>) {
        self.settings.recognition.ask_confirmation = false;
        self.save_settings();
        self.accept_update(cx);
    }

    /// NP-13 / SET-REC-04: notify (and bring Seiton forward) once per file.
    pub(crate) fn recognition_feedback(
        &mut self,
        key: &str,
        recognized: bool,
        body: String,
        cx: &mut Context<Self>,
    ) {
        if self.lib.notified.as_deref() == Some(key) {
            return;
        }
        self.lib.notified = Some(key.to_string());
        let r = &self.settings.recognition;
        let (notify, show) = if recognized {
            (r.notify_recognized, r.show_on_recognized)
        } else {
            (r.notify_not_recognized, r.show_on_not_recognized)
        };
        if notify && !self.window_active {
            seiton_platform::shell::notify(
                if recognized {
                    "Now playing"
                } else {
                    "Not recognized"
                },
                &body,
            );
        }
        if show && !self.window_active {
            cx.defer(crate::desktop::show_main_window);
        }
    }
}
