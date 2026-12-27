//! Download queue (14): commands and job processing.

use super::{ClientDown, ClientWait, TorrentEvent, TorrentService};
use crate::clients::{AddOutcome, AddRequest, ClientBackend, ClientError, ClientFile};
use crate::download::{
    DownloadOrigin, DownloadRequest, DownloadState, FileSelection, JobError,
    is_forbidden_destination, is_magnet, missing_root, retry_delay, torrent_file_name,
    validate_torrent_response,
};
use crate::lookup::{analyzer_media, smart_select};
use crate::magnet::{build_magnet, extract_info_hash};
use crate::model::MediaId;
use crate::net::HttpRequest;
use crate::notify;
use crate::search::TorrentPreview;
use crate::settings::{ClientKind, QueueStart};
use crate::util::url_host;
use std::path::PathBuf;
use std::time::Duration;

/// How long a started client gets to answer (15.1), and a torrent to list its files (14.8).
pub(super) const CLIENT_START_SECS: i64 = 30;
const FILES_TIMEOUT_SECS: i64 = 120;
/// How often a download looks whether the drive of its folder is back.
const FOLDER_WAIT_SECS: i64 = 60;
/// How often downloads waiting for a closed client ask it again (#285).
pub(super) const CLIENT_WAIT_SECS: i64 = 30;
/// Seiton starts a client by itself at most this often (#285): one that runs with its Web UI
/// off would otherwise be started again at every check.
pub(super) const CLIENT_RESTART_SECS: i64 = 600;

/// What one pass over a job came to (#256). The waiting steps hand the service loop back, so a
/// check, a search or a re-examine never sits behind a client start or a metadata fetch.
pub(super) enum JobStep {
    /// Handed off.
    Done {
        /// The status text.
        message: String,
        /// The client did not have the torrent before this job.
        added: bool,
    },
    /// In the client, which has no file list for the selection yet: look again next pass.
    AwaitFiles,
    /// The client executable was started and does not answer yet: try again next pass.
    ClientStarting,
    /// The client does not answer and is not being started (#285): wait for it. A normal
    /// state like being offline, not a failed attempt.
    ClientWaiting,
    /// Cancelled, removed or retried before anything was handed off.
    Dropped,
}

impl TorrentService {
    // ---- downloads -------------------------------------------------------------------------

    pub fn downloads(&self) -> Vec<DownloadRequest> {
        self.inner.db.downloads().unwrap_or_default()
    }

    pub fn retry_download(&self, id: i64) {
        if let Some(mut d) = self.inner.db.download(id).ok().flatten() {
            d.client = self.state().settings.download.client;
            d.state = DownloadState::Queued;
            d.last_error = None;
            d.next_attempt_at = None;
            d.attempts = 0;
            self.report(self.inner.db.update_download(&d, self.now()));
            self.emit(TorrentEvent::DownloadsChanged);
            self.wake();
        }
    }

    pub fn cancel_download(&self, id: i64) {
        if self.cancel(id) {
            self.emit(TorrentEvent::DownloadsChanged);
        }
    }

    pub fn remove_download(&self, id: i64) {
        // The queue may be busy with it.
        self.cancel(id);
        self.report(self.inner.db.delete_download(id));
        self.emit(TorrentEvent::DownloadsChanged);
    }

    /// `false`: there was nothing to cancel. What the queue adds for the job after this, it takes
    /// back itself ([`Self::take_back`]).
    fn cancel(&self, id: i64) -> bool {
        while let Some(mut d) = self.inner.db.download(id).ok().flatten()
            && d.state.is_active()
        {
            let from = std::mem::replace(&mut d.state, DownloadState::Cancelled);
            // Again when the queue took the job a step further in between.
            if self.update_from(&mut d, from) {
                self.state().files_deadline.remove(&id);
                self.remove_unchosen(&d);
                return true;
            }
        }
        false
    }

    /// Save a job that was read in state `from`. `false`: somebody else changed it since
    /// (cancelled, held, or moved to another client while waiting). A job returning to `Queued`
    /// follows the currently selected client, clearing any wait time for its old client.
    fn update_from(&self, d: &mut DownloadRequest, from: DownloadState) -> bool {
        let from_client = d.client;
        if d.state == DownloadState::Queued {
            let selected = self.state().settings.download.client;
            if d.client != selected {
                d.client = selected;
                d.next_attempt_at = None;
            }
        }
        let saved = self
            .inner
            .db
            .update_download_from(d, from, from_client, self.now());
        // A failed write is not a change: it was reported.
        self.report(saved) != Some(false)
    }

    /// "Start" on a held download (#285): it joins the queue.
    pub fn start_download(&self, id: i64) {
        if let Some(mut d) = self.inner.db.download(id).ok().flatten()
            && d.state == DownloadState::Held
        {
            d.state = DownloadState::Queued;
            d.next_attempt_at = None;
            self.report(self.inner.db.update_download(&d, self.now()));
            self.emit(TorrentEvent::DownloadsChanged);
            self.wake();
        }
    }

    /// "Start all" on the Torrents page (#285): every held download joins the queue.
    pub fn start_held_downloads(&self) {
        let started = self.report(self.inner.db.start_held_downloads(self.now()));
        if started.unwrap_or(0) > 0 {
            self.emit(TorrentEvent::DownloadsChanged);
            self.wake();
        }
    }

    /// "Hold" on a queued download (#285): it stays until started again. Only a job that is
    /// exactly `Queued`; one already on its way to the client is not taken back.
    pub fn hold_download(&self, id: i64) {
        if let Some(mut d) = self.inner.db.download(id).ok().flatten()
            && d.state == DownloadState::Queued
        {
            d.state = DownloadState::Held;
            d.next_attempt_at = None;
            self.report(self.inner.db.update_download(&d, self.now()));
            self.emit(TorrentEvent::DownloadsChanged);
        }
    }

    /// Enqueue search results (drawer "Download N torrents").
    pub fn download_results(
        &self,
        torrents: &[TorrentPreview],
        media_id: Option<MediaId>,
        destination: Option<PathBuf>,
        selection: Option<FileSelection>,
        add_to_list: bool,
    ) {
        let s = self.settings_snapshot();
        let now = self.now();
        // D-37: the suggested new subfolder becomes the anime's folder, as for feed downloads.
        let assign = media_id
            .and_then(|id| self.destination(self.anime_view(id).as_ref(), ""))
            .is_some_and(|(p, assign)| assign && destination.as_ref() == Some(&p));
        for t in torrents {
            let mut req = DownloadRequest::from_item(
                &t.torrent.item,
                media_id,
                t.range,
                DownloadOrigin::Search,
            );
            req.destination = destination.clone();
            req.assign_folder = assign;
            req.file_selection = selection.clone();
            req.add_to_list = add_to_list && media_id.is_some();
            req.client = s.download.client;
            self.enqueue(req, now);
            if let (Some(id), Some(range)) = (media_id, t.range) {
                self.taken(id, range);
            }
        }
        self.emit(TorrentEvent::DownloadsChanged);
        self.wake();
    }

    /// The queue starts only when the user presses Start (#285): new downloads are held.
    pub fn queue_held(&self) -> bool {
        self.state().settings.download.queue_start == QueueStart::Manual
    }

    /// Every download enters the queue here (14.1, #285), whoever asked for it: queued, or on
    /// hold when the queue starts on a button. `None`: an active duplicate.
    pub(super) fn enqueue(&self, mut req: DownloadRequest, now: i64) -> Option<i64> {
        req.state = if self.queue_held() {
            DownloadState::Held
        } else {
            DownloadState::Queued
        };
        self.report(self.inner.db.enqueue_download(&req, now))
            .flatten()
    }

    // ---- download queue (14) ------------------------------------------------------------------

    pub(super) async fn process_downloads(&self) {
        loop {
            if self.state().shutdown {
                return;
            }
            let now = self.now();
            let Some(mut job) = self.inner.db.next_download(now).ok().flatten() else {
                return;
            };
            // Its state in the database while it is worked on. Whoever cancels, removes or retries
            // it changes that, and then this run has nothing to say about it any more.
            let mut from = job.state;
            if from == DownloadState::Queued
                && let Some(root) = self.missing_root(&job)
            {
                // Not a failed attempt: a drive comes back.
                let waits = format!("{} is not connected.", root.display());
                let news = job.last_error.as_ref() != Some(&waits);
                job.last_error = Some(waits);
                job.next_attempt_at = Some(now + FOLDER_WAIT_SECS);
                self.update_from(&mut job, from);
                if news {
                    self.emit(TorrentEvent::DownloadsChanged);
                }
                continue;
            }
            let result = if job.state == DownloadState::AwaitingFiles {
                self.poll_files(&job).await
            } else {
                // The client first (#285): while it is closed nothing is fetched or counted.
                match self.client_ready(job.client).await {
                    Ok(None) => {
                        job.state = DownloadState::Fetching;
                        // Held, cancelled, removed or switched to another client while asked: leave it.
                        if !self.update_from(&mut job, from) {
                            continue;
                        }
                        from = job.state;
                        self.emit(TorrentEvent::DownloadsChanged);
                        self.run_job(&mut job).await
                    }
                    Ok(Some(step)) => Ok(step),
                    Err(e) => Err(e),
                }
            };
            let now = self.now();
            if !matches!(result, Ok(JobStep::AwaitFiles)) {
                self.state().files_deadline.remove(&job.id);
            }
            // Another client's torrent waits for its files only when the job added it.
            let added = match &result {
                Ok(JobStep::Done { added, .. }) => *added,
                Ok(JobStep::AwaitFiles) => job.client != ClientKind::Builtin,
                _ => false,
            };
            match result {
                Ok(JobStep::Dropped) => continue,
                Ok(JobStep::AwaitFiles) => {
                    let first = from != DownloadState::AwaitingFiles;
                    if first {
                        // A wait left from before a cancel and a retry does not count.
                        self.state().files_deadline.remove(&job.id);
                    }
                    job.state = DownloadState::AwaitingFiles;
                    job.last_error = None;
                    // A `.torrent` has its files at once: look in this pass, then once a second.
                    job.next_attempt_at = Some(if first { now } else { now + 1 });
                    if !self.update_from(&mut job, from) {
                        self.take_back(&job, added).await;
                        continue;
                    }
                    if !first {
                        // Nothing the downloads list shows has changed.
                        continue;
                    }
                }
                Ok(step @ (JobStep::ClientStarting | JobStep::ClientWaiting)) => {
                    // Not a failed attempt (#285): the job keeps its count and its place, and
                    // every other job for this client waits with it, so the client is asked
                    // once per pass. A started client is asked each second, a closed one on
                    // the slow timer (or at once when the app's probe or "Start" says so).
                    let delay = match step {
                        JobStep::ClientStarting => 1,
                        _ => CLIENT_WAIT_SECS,
                    };
                    let tried = job.client;
                    let quiet = from != DownloadState::Fetching && job.last_error.is_none();
                    if from != DownloadState::AwaitingFiles {
                        job.state = DownloadState::Queued;
                    }
                    job.last_error = None;
                    job.next_attempt_at = Some(now + delay);
                    if !self.update_from(&mut job, from) {
                        self.take_back(&job, added).await;
                        continue;
                    }
                    self.report(self.inner.db.defer_client_jobs(tried, now + delay));
                    self.restart_file_waits(tried);
                    if quiet && job.client == tried {
                        // The rows follow `client_wait()`; nothing else has changed.
                        continue;
                    }
                }
                Ok(JobStep::Done { message, .. }) => {
                    job.state = DownloadState::HandedOff;
                    if job.client == ClientKind::Builtin {
                        // Finds the row again when the download is complete (#361).
                        job.info_hash = job_hash(&job);
                    }
                    job.last_error = None;
                    job.next_attempt_at = None;
                    if !self.update_from(&mut job, from) {
                        self.take_back(&job, added).await;
                        continue;
                    }
                    self.on_handed_off(&job);
                    #[cfg(feature = "builtin-client")]
                    self.inner.builtin.finish_downloads();
                    self.emit(TorrentEvent::DownloadFinished {
                        title: job.title.clone(),
                        ok: true,
                        message,
                        add_to_list: job.media_id.filter(|_| job.add_to_list),
                    });
                }
                Err(e) => {
                    job.attempts += 1;
                    job.last_error = Some(e.message().to_string());
                    let delay = match &e {
                        JobError::Transient(_) => retry_delay(job.attempts),
                        JobError::Permanent(_) => None,
                    };
                    match delay {
                        Some(d) => {
                            job.state = DownloadState::Queued;
                            job.next_attempt_at = Some(now + d);
                        }
                        None => job.state = DownloadState::Failed,
                    }
                    if !self.update_from(&mut job, from) {
                        self.take_back(&job, added).await;
                        continue;
                    }
                    if job.state == DownloadState::Failed {
                        self.remove_unchosen(&job);
                    }
                    let message = format!("Download failed: {}", e.message());
                    self.emit(TorrentEvent::DownloadFinished {
                        title: job.title.clone(),
                        ok: false,
                        message,
                        add_to_list: None,
                    });
                }
            }
            self.emit(TorrentEvent::DownloadsChanged);
        }
    }

    fn missing_root(&self, job: &DownloadRequest) -> Option<PathBuf> {
        let st = self.state();
        let destination = job.destination.as_deref()?;
        missing_root(destination, &st.settings.download, &st.library.roots)
    }

    pub(super) fn on_handed_off(&self, job: &DownloadRequest) {
        // D-37: the created subfolder becomes the anime's folder only now. Another application
        // may not have made it, or saved the files elsewhere.
        if job.assign_folder
            && let (Some(id), Some(dest)) = (job.media_id, &job.destination)
            && dest.is_dir()
        {
            let store = self.inner.db.store();
            let mut u = store.get_anime_user(id).ok().flatten().unwrap_or_default();
            if u.folder.trim().is_empty() {
                u.folder = dest.to_string_lossy().into_owned();
                if self.report(store.set_anime_user(id, &u)).is_some() {
                    self.emit(TorrentEvent::AnimeFolderSet(id));
                }
            }
        }
    }

    pub(super) async fn run_job(&self, job: &mut DownloadRequest) -> Result<JobStep, JobError> {
        let s = self.settings_snapshot();
        // Other clients have a default folder of their own.
        if job.client == ClientKind::Builtin && job.destination.is_none() {
            job.destination = self.state().config.default_folder.clone();
        }
        if let Some(d) = &job.destination {
            if is_forbidden_destination(d) || !d.is_absolute() {
                return Err(JobError::Permanent(format!(
                    "Invalid destination: {}",
                    d.display()
                )));
            }
            if job.client != ClientKind::External && std::fs::create_dir_all(d).is_err() {
                return Err(JobError::Permanent(format!(
                    "Invalid destination: {}",
                    d.display()
                )));
            }
        }
        // A saved `.torrent` of an earlier try is better.
        if job.magnet.is_none()
            && !job.torrent_file.as_ref().is_some_and(|p| p.is_file())
            && let Some(h) = &job.info_hash
            && job.client != ClientKind::External
        {
            job.magnet = Some(build_magnet(h, &job.title, &s.download.trackers));
        }
        match job.client {
            ClientKind::External => {
                let magnet = is_magnet(job, &s.download);
                let target = if magnet {
                    job.magnet.clone().unwrap_or_else(|| job.link.clone())
                } else {
                    self.fetch_torrent_file(job)
                        .await?
                        .0
                        .to_string_lossy()
                        .into_owned()
                };
                // Nothing can be taken back once it is opened.
                if !self.update_from(job, job.state) {
                    return Ok(JobStep::Dropped);
                }
                if s.download.external.open {
                    let dest = if s.download.use_anime_folder {
                        job.destination.as_deref()
                    } else {
                        None
                    };
                    let r = if crate::download::uses_custom_app(&s.download) {
                        let (args, hidden) = crate::download::external_command(
                            &s.download.external.path,
                            &target,
                            dest,
                            &s.download.external.extra_args,
                        );
                        self.inner
                            .launcher
                            .spawn(s.download.external.path.trim(), &args, hidden)
                    } else {
                        self.inner.launcher.open(&target)
                    };
                    r.map_err(|e| JobError::Permanent(e.to_string()))?;
                }
                Ok(JobStep::Done {
                    message: if magnet {
                        "Opened magnet link."
                    } else {
                        "Torrent file downloaded."
                    }
                    .into(),
                    added: false,
                })
            }
            kind => {
                // `client_ready` found it answering just before.
                let client = self.client_for(kind).ok_or_else(|| {
                    JobError::Permanent("No torrent client is configured.".into())
                })?;
                let mut add = AddRequest {
                    magnet: job
                        .magnet
                        .clone()
                        .or_else(|| job.link.starts_with("magnet:").then(|| job.link.clone())),
                    filename: job.title.clone(),
                    destination: job.destination.clone(),
                    media_id: job.media_id,
                    paused: false,
                    ..Default::default()
                };
                if let Some(magnet) = &add.magnet {
                    // The feed can say another one than the client will know the torrent by.
                    if let Some(hash) = extract_info_hash(magnet) {
                        job.info_hash = Some(hash);
                    }
                } else {
                    let (path, meta) = self.fetch_torrent_file(job).await?;
                    add.torrent_file = std::fs::read(&path).ok();
                    job.info_hash = Some(meta);
                }
                let choose = job.file_selection.is_some() && job_hash(job).is_some();
                add.choose_files = choose;
                // Saved before the add: removing the job finds the torrent by its hash.
                if !self.update_from(job, job.state) {
                    return Ok(JobStep::Dropped);
                }
                let outcome = match client.add(add).await {
                    Ok(o) => o,
                    // Closed in the meantime: wait for it like any other job (#285).
                    Err(ClientError::Unreachable(_)) => {
                        if self.state().settings.download.client != kind {
                            return Ok(JobStep::ClientWaiting);
                        }
                        return Ok(self.client_unreachable(kind, client.name()));
                    }
                    Err(e) => return Err(client_job_error(e)),
                };
                // The built-in client can add files to a torrent it has (15.6). Another client's
                // torrent is the user's own: its selection is left alone.
                if choose && (outcome == AddOutcome::Added || kind == ClientKind::Builtin) {
                    return Ok(JobStep::AwaitFiles);
                }
                Ok(JobStep::Done {
                    message: ADDED.into(),
                    added: outcome == AddOutcome::Added,
                })
            }
        }
    }

    /// The job was cancelled, removed or retried while the client got its torrent: that goes
    /// again, unless the client had it before.
    pub(super) async fn take_back(&self, job: &DownloadRequest, added: bool) {
        self.state().files_deadline.remove(&job.id);
        self.remove_unchosen(job);
        if added
            && let (Some(client), Some(hash)) = (self.client_for(job.client), job_hash(job))
            && let Err(e) = client.remove(vec![hash], false).await
        {
            tracing::warn!("could not remove {} again: {e}", job.title);
        }
    }

    // ---- the client (15.1, #285) ----------------------------------------------------------------

    /// Whether the job's API client answers before the job uses it (15.1, #285). `None`: go on.
    /// `Some(step)`: it is being started or is closed, and the job waits without counting an
    /// attempt. Only "cannot connect" counts as closed; a wrong password or a broken answer is
    /// a real error.
    async fn client_ready(&self, kind: ClientKind) -> Result<Option<JobStep>, JobError> {
        if kind == ClientKind::External {
            return Ok(None);
        }
        let client = self
            .client_for(kind)
            .ok_or_else(|| JobError::Permanent("No torrent client is configured.".into()))?;
        match client.test().await {
            Ok(_) => {
                self.client_answered(kind);
                Ok(None)
            }
            Err(ClientError::Auth) => {
                Err(JobError::Permanent("Invalid username or password.".into()))
            }
            Err(ClientError::Unreachable(_)) => {
                if self.state().settings.download.client != kind {
                    return Ok(Some(JobStep::Dropped));
                }
                Ok(Some(self.client_unreachable(kind, client.name())))
            }
            Err(e) => Err(JobError::Transient(e.to_string())),
        }
    }

    /// The client answered: whatever waited for it goes on (#285).
    pub(super) fn client_answered(&self, kind: ClientKind) {
        // Its wait, start time and notification go; another client's wait stays.
        let was_down = self.state().client_down.remove(&kind).is_some();
        if was_down {
            self.emit(TorrentEvent::ClientWaitChanged);
        }
    }

    /// The client did not answer (15.1 "Start", #285). Start it when the setting allows, an
    /// executable is known and Seiton did not start it lately; a started one gets
    /// [`CLIENT_START_SECS`] to answer. Otherwise the downloads wait for it: one notification
    /// per wait, and no attempt is ever counted.
    pub(super) fn client_unreachable(&self, kind: ClientKind, name: &str) -> JobStep {
        let now = self.now();
        let (auto, before) = {
            let st = self.state();
            (
                st.settings.download.start_client,
                st.client_down.get(&kind).copied(),
            )
        };
        let exe = self.client_executable(kind);
        let mut down = ClientDown {
            started_at: before.and_then(|d| d.started_at),
            starting: false,
            can_start: exe.is_some(),
            notified: before.is_some_and(|d| d.notified),
        };
        if down
            .started_at
            .is_some_and(|at| now - at < CLIENT_START_SECS)
        {
            down.starting = true;
        } else if auto
            && let Some(exe) = exe
            && down
                .started_at
                .is_none_or(|at| now - at >= CLIENT_RESTART_SECS)
        {
            // Started at most once per CLIENT_RESTART_SECS, whether it worked or not.
            down.started_at = Some(now);
            match self.inner.launcher.spawn(&exe, &[], false) {
                Ok(()) => down.starting = true,
                Err(e) => tracing::warn!("could not start {name} ({exe}): {e}"),
            }
        }
        let first = !down.starting && !down.notified;
        down.notified |= first;
        let visible = |d: Option<ClientDown>| d.map(|d| (d.starting, d.can_start));
        let changed = {
            let mut st = self.state();
            let before = st.client_down.insert(kind, down);
            visible(before) != visible(Some(down))
        };
        if first {
            let jobs = self.inner.db.client_job_count(kind).unwrap_or(0).max(1);
            self.emit(TorrentEvent::Notify(notify::client_offline(name, jobs)));
        }
        if changed {
            self.emit(TorrentEvent::ClientWaitChanged);
        }
        if down.starting {
            JobStep::ClientStarting
        } else {
            JobStep::ClientWaiting
        }
    }

    /// The executable to start `kind` with: the path from Settings > Torrents, else
    /// the one found on this computer (#285, TOR-13).
    fn client_executable(&self, kind: ClientKind) -> Option<String> {
        let configured = {
            let st = self.state();
            match kind {
                ClientKind::QBittorrent => executable_path(&st.settings.clients.qbittorrent.path),
                ClientKind::Transmission => executable_path(&st.settings.clients.transmission.path),
                ClientKind::Builtin | ClientKind::External => return None,
            }
        };
        if !configured.is_empty() {
            return Some(configured);
        }
        self.found_client(kind)
            .map(|p| p.to_string_lossy().into_owned())
    }

    /// The client's executable found on this computer, whatever is configured (#285): the
    /// settings show it when no path is typed.
    pub fn found_client(&self, kind: ClientKind) -> Option<PathBuf> {
        if matches!(kind, ClientKind::Builtin | ClientKind::External) {
            return None;
        }
        self.inner.launcher.find_client(kind)
    }

    /// Settings changed while downloads wait: a path typed now makes "Start" possible.
    pub(super) fn refresh_can_start(&self) {
        let kinds: Vec<ClientKind> = self.state().client_down.keys().copied().collect();
        let mut changed = false;
        for kind in kinds {
            let can = self.client_executable(kind).is_some();
            if let Some(d) = self.state().client_down.get_mut(&kind)
                && d.can_start != can
            {
                d.can_start = can;
                changed = true;
            }
        }
        if changed {
            self.emit(TorrentEvent::ClientWaitChanged);
        }
    }

    /// Downloads waiting for a closed client, or for one being started (#285). `None` when
    /// nothing waits. When two clients are closed (the client was switched while jobs
    /// waited), the selected one is shown first.
    pub fn client_wait(&self) -> Option<ClientWait> {
        let (selected, mut down) = {
            let st = self.state();
            let down: Vec<(ClientKind, ClientDown)> =
                st.client_down.iter().map(|(k, d)| (*k, *d)).collect();
            (st.settings.download.client, down)
        };
        down.sort_by_key(|(k, _)| (*k != selected, k.as_str()));
        down.into_iter().find_map(|(kind, d)| {
            let jobs = self.inner.db.client_job_count(kind).unwrap_or(0);
            (jobs > 0).then_some(ClientWait {
                client: kind,
                starting: d.starting,
                jobs,
                can_start: d.can_start,
            })
        })
    }

    /// "Start qBittorrent" (#285): start the client now, whatever the setting says, and let
    /// the downloads waiting for it try again at once. The error is for the user.
    pub fn start_client(&self, kind: ClientKind) -> Result<(), String> {
        let Some(exe) = self.client_executable(kind) else {
            return Err(format!(
                "Could not find {}. Set its path in Settings \u{203a} Torrents \u{203a} Clients.",
                kind.label()
            ));
        };
        self.inner
            .launcher
            .spawn(&exe, &[], false)
            .map_err(|e| format!("Could not start {}: {e}", kind.label()))?;
        let now = self.now();
        let mut st = self.state();
        let d = st.client_down.entry(kind).or_default();
        d.started_at = Some(now);
        d.starting = true;
        d.can_start = true;
        drop(st);
        self.report(self.inner.db.wake_client_jobs(kind, now));
        self.emit(TorrentEvent::ClientWaitChanged);
        self.wake();
        Ok(())
    }

    /// The app's own probe reached the client (#285): the downloads waiting for it go on now
    /// instead of at the next slow check.
    pub fn client_reachable(&self, kind: ClientKind) {
        let woken = self.report(self.inner.db.wake_client_jobs(kind, self.now()));
        if woken.unwrap_or(0) > 0 {
            self.wake();
        }
    }

    /// The file-list waits of `kind`'s jobs start over once the client is back (#285): a
    /// closed client must not use up their two minutes.
    fn restart_file_waits(&self, kind: ClientKind) {
        let waiting: Vec<i64> = self
            .downloads()
            .into_iter()
            .filter(|d| d.client == kind && d.state == DownloadState::AwaitingFiles)
            .map(|d| d.id)
            .collect();
        let mut st = self.state();
        for id in waiting {
            st.files_deadline.remove(&id);
        }
    }

    /// One look at the file list of a job in `AwaitingFiles` (14.8, #256): apply the selection
    /// when the client has the files, give up after [`FILES_TIMEOUT_SECS`] of the client
    /// answering without them. Failures remove the torrent (D-40: keep data), the built-in
    /// client's only when it is new.
    pub(super) async fn poll_files(&self, job: &DownloadRequest) -> Result<JobStep, JobError> {
        let fail = |e: &str| JobError::Permanent(e.into());
        let client = self
            .client_for(job.client)
            .ok_or_else(|| fail("No torrent client is configured."))?;
        let (Some(hash), Some(sel)) = (job_hash(job), &job.file_selection) else {
            return Ok(JobStep::Done {
                message: ADDED.into(),
                added: false,
            });
        };
        // A closed client is waited for, not counted as "no files yet" (#285).
        let files = match client.files(hash.clone()).await {
            Ok(files) => {
                self.client_answered(job.client);
                files
            }
            Err(ClientError::Unreachable(_)) => {
                return Ok(self.client_unreachable(job.client, client.name()));
            }
            Err(_) => Vec::new(),
        };
        let now = self.now();
        let deadline = *self
            .state()
            .files_deadline
            .entry(job.id)
            .or_insert(now + FILES_TIMEOUT_SECS);
        if files.is_empty() {
            if now < deadline {
                return Ok(JobStep::AwaitFiles);
            }
            // The built-in client's may be from an earlier job: see `remove_unchosen`.
            if job.client != ClientKind::Builtin {
                let _ = client.remove(vec![hash], false).await;
            }
            return Err(fail("Timed out waiting for torrent files."));
        }
        #[cfg(feature = "builtin-client")]
        if job.client == ClientKind::Builtin {
            // Nothing of a new torrent is wanted yet, so there is nothing to pause or deselect.
            let unwanted = self.unwanted_files(sel, job.media_id, &files);
            let unwanted = unwanted.map_err(JobError::Permanent)?;
            let mut wanted: Vec<u32> = files.iter().map(|f| f.index).collect();
            wanted.retain(|i| !unwanted.contains(i));
            let builtin = &self.inner.builtin;
            let added = builtin.unchosen().contains(&hash.to_lowercase());
            let chosen = builtin.choose(&hash.to_lowercase(), &wanted, job.media_id);
            chosen.map_err(client_job_error)?;
            return Ok(JobStep::Done {
                message: ADDED.into(),
                added,
            });
        }
        self.select_files(client.as_ref(), &hash, sel, job.media_id, &files)
            .await?;
        Ok(JobStep::Done {
            message: ADDED.into(),
            added: true,
        })
    }

    /// The files a selection leaves out.
    fn unwanted_files(
        &self,
        sel: &FileSelection,
        media: Option<MediaId>,
        files: &[ClientFile],
    ) -> Result<Vec<u32>, String> {
        match sel {
            FileSelection::Deselect(i) => Ok(i.clone()),
            FileSelection::Episodes(eps) => {
                let (media, data) = analyzer_media(self.inner.db.store(), media);
                smart_select(files, eps, &media, &data)
            }
        }
    }

    /// The job's selection will not come any more. Of the built-in client's torrent nothing was
    /// downloaded yet, unless an earlier job asked for some of it: then it stays. So does one
    /// that another job waits for.
    fn remove_unchosen(&self, job: &DownloadRequest) {
        #[cfg(feature = "builtin-client")]
        if job.client == ClientKind::Builtin
            && job.file_selection.is_some()
            && let Some(hash) = job_hash(job)
            && !self.waits_for_files(&hash, Some(job.id))
        {
            self.inner.builtin.remove_unchosen(&hash);
        }
        #[cfg(not(feature = "builtin-client"))]
        let _ = job;
    }

    /// Whether a job, other than `except`, still has to choose from this torrent of the built-in
    /// client.
    #[cfg(feature = "builtin-client")]
    fn waits_for_files(&self, hash: &str, except: Option<i64>) -> bool {
        self.downloads().iter().any(|d| {
            d.client == ClientKind::Builtin
                && d.state == DownloadState::AwaitingFiles
                && Some(d.id) != except
                && job_hash(d).is_some_and(|h| h.eq_ignore_ascii_case(hash))
        })
    }

    /// Torrents that would wait for a choice forever: Seiton ended between the add and the
    /// choice, and nothing is left to make it. A job that adds its torrent again needs no old one.
    #[cfg(feature = "builtin-client")]
    pub(super) fn remove_forgotten(&self) {
        for hash in self.inner.builtin.unchosen() {
            if !self.waits_for_files(&hash, None) {
                self.inner.builtin.remove_unchosen(&hash);
            }
        }
    }

    /// Torrents of the built-in client without a download that shows them: earlier versions
    /// forgot those after a while. They get one, so nothing runs that the Torrents page does not
    /// have. Which episodes they are is not known, so none counts as downloaded.
    #[cfg(feature = "builtin-client")]
    pub(super) fn adopt_builtin_torrents(&self) {
        use DownloadState::{Cancelled, Held, Queued};
        let shown: std::collections::HashSet<String> = self
            .downloads()
            .iter()
            .filter(|d| d.client == ClientKind::Builtin)
            // One that still has to start says nothing about a torrent that runs already.
            .filter(|d| !matches!(d.state, Cancelled | Held | Queued))
            .filter_map(|d| Some(job_hash(d)?.to_lowercase()))
            .collect();
        let unchosen = self.inner.builtin.unchosen();
        let torrents = self.report(self.inner.db.builtin_torrents());
        let mut adopted = false;
        for t in torrents.unwrap_or_default() {
            if !shown.contains(&t.hash) && !unchosen.contains(&t.hash) {
                adopted |= self
                    .report(self.inner.db.adopt_builtin_torrent(&t))
                    .is_some();
            }
        }
        if adopted {
            self.emit(TorrentEvent::DownloadsChanged);
        }
    }

    /// Smart select / deselect (14.8). Failures remove the torrent (D-40: keep data).
    pub(super) async fn select_files(
        &self,
        client: &dyn ClientBackend,
        hash: &str,
        sel: &FileSelection,
        media: Option<MediaId>,
        files: &[ClientFile],
    ) -> Result<(), JobError> {
        let fail = |e: String| JobError::Permanent(e);
        let remove = || client.remove(vec![hash.to_string()], false);
        if client.pause(vec![hash.to_string()]).await.is_err() {
            let _ = remove().await;
            return Err(fail("Could not pause the torrent.".into()));
        }
        let unwanted = match self.unwanted_files(sel, media, files) {
            Ok(u) => u,
            Err(e) => {
                let _ = remove().await;
                return Err(fail(e));
            }
        };
        if !unwanted.is_empty()
            && client
                .set_file_priority(hash.to_string(), unwanted, 0)
                .await
                .is_err()
        {
            let _ = remove().await;
            return Err(fail("Could not deselect files.".into()));
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        let _ = client.resume(vec![hash.to_string()]).await;
        Ok(())
    }

    /// Download and validate the `.torrent` (14.4); returns (path, info hash).
    pub(super) async fn fetch_torrent_file(
        &self,
        job: &mut DownloadRequest,
    ) -> Result<(PathBuf, String), JobError> {
        if let Some(p) = job.torrent_file.clone().filter(|p| p.is_file())
            && let Some(m) = std::fs::read(&p)
                .ok()
                .and_then(|b| crate::magnet::parse_torrent(&b))
        {
            return Ok((p, m.info_hash));
        }
        let url = job.link.clone();
        if url.is_empty() || url.starts_with("magnet:") {
            return Err(JobError::Permanent("Missing torrent link.".into()));
        }
        let req = HttpRequest {
            max_bytes: 5 * 1024 * 1024,
            ..HttpRequest::get(&url).header("Accept", "application/x-bittorrent, */*")
        };
        let resp = self
            .inner
            .http
            .send(req)
            .await
            .map_err(|e| JobError::Transient(e.to_string()))?;
        if resp.status == 429 || resp.status == 503 || resp.status == 403 {
            let host = url_host(&url);
            if let Some(m) = crate::net::ddos_message(
                &host,
                resp.status,
                resp.header("server").unwrap_or_default(),
            ) {
                return Err(JobError::Transient(m));
            }
        }
        let meta = validate_torrent_response(
            &url,
            resp.status,
            resp.header("content-type"),
            resp.header("content-disposition").is_some(),
            &resp.body,
        )?;
        let dir = self.torrent_dir(&job.source_id);
        std::fs::create_dir_all(&dir).map_err(|e| {
            tracing::warn!(
                "Could not create torrent cache folder {}: {e}",
                dir.display()
            );
            JobError::Permanent("Could not save torrent file.".into())
        })?;
        let base = torrent_file_name(&job.title);
        let stem = base.trim_end_matches(".torrent").to_string();
        let mut path = dir.join(&base);
        let mut n = 2;
        while path.exists() {
            let same = std::fs::read(&path)
                .ok()
                .and_then(|b| crate::magnet::parse_torrent(&b))
                .is_some_and(|m| m.info_hash == meta.info_hash);
            if same {
                break;
            }
            path = dir.join(format!("{stem} ({n}).torrent"));
            n += 1;
        }
        std::fs::write(&path, &resp.body).map_err(|e| {
            tracing::warn!("Could not write torrent file {}: {e}", path.display());
            JobError::Permanent("Could not save torrent file.".into())
        })?;
        if !path.is_file() {
            return Err(JobError::Permanent(
                "Torrent file could not be saved.".into(),
            ));
        }
        job.torrent_file = Some(path.clone());
        job.info_hash = Some(meta.info_hash.clone());
        Ok((path, meta.info_hash))
    }
}

const ADDED: &str = "Added to torrent client.";

/// The info hash the client knows the job's torrent by.
fn job_hash(job: &DownloadRequest) -> Option<String> {
    job.info_hash
        .clone()
        .or_else(|| job.magnet.as_deref().and_then(extract_info_hash))
}

fn client_job_error(e: ClientError) -> JobError {
    match e {
        ClientError::Unreachable(m) | ClientError::Other(m) => JobError::Transient(m),
        ClientError::Auth => JobError::Permanent("Invalid username or password.".into()),
        ClientError::Rejected(m) => JobError::Permanent(m),
    }
}

/// The executable path typed in Settings > Torrents, as one program path: trimmed
/// and without the quotes Windows' "Copy as path" puts around it (#285). It is spawned as is,
/// never through a shell.
fn executable_path(typed: &str) -> String {
    let s = typed.trim();
    s.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(s)
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::executable_path;

    #[test]
    fn typed_executable_paths_lose_quotes() {
        let p = r"C:\Program Files\qBittorrent\qbittorrent.exe";
        assert_eq!(executable_path(&format!(" \"{p}\" ")), p);
        assert_eq!(executable_path(p), p);
        assert_eq!(executable_path("  "), "");
        assert_eq!(executable_path("\"\""), "");
    }
}
