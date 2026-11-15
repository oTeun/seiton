//! Download queue (14): commands and job processing.

use super::feed::archive_entry;
use super::{TorrentEvent, TorrentService};
use crate::clients::{AddOutcome, AddRequest, ClientBackend, ClientError, ClientFile};
use crate::download::{
    DownloadOrigin, DownloadRequest, DownloadState, FileSelection, JobError,
    is_forbidden_destination, is_magnet, retry_delay, torrent_file_name, validate_torrent_response,
};
use crate::lookup::{analyzer_media, smart_select};
use crate::magnet::{build_magnet, extract_info_hash};
use crate::model::{AnimeLookup, MediaId, TorrentItem};
use crate::net::HttpRequest;
use crate::notify;
use crate::search::ProviderTorrent;
use crate::settings::ClientKind;
use crate::util::url_host;
use std::path::PathBuf;
use std::time::Duration;

/// How long a started client gets to answer (15.1), and a torrent to list its files (14.8).
const CLIENT_START_SECS: i64 = 30;
const FILES_TIMEOUT_SECS: i64 = 120;

/// What one pass over a job came to (#256). The waiting steps hand the service loop back, so a
/// check, a search or a re-examine never sits behind a client start or a metadata fetch.
pub(super) enum JobStep {
    /// Handed off, with the status text.
    Done(String),
    /// In the client, which has no file list for the selection yet: look again next pass.
    AwaitFiles,
    /// The client executable was started and does not answer yet: try again next pass.
    ClientStarting,
}

impl TorrentService {
    // ---- downloads -------------------------------------------------------------------------

    pub fn downloads(&self) -> Vec<DownloadRequest> {
        self.inner.db.downloads().unwrap_or_default()
    }

    pub fn retry_download(&self, id: i64) {
        if let Some(mut d) = self.inner.db.download(id).ok().flatten() {
            d.state = DownloadState::Queued;
            d.next_attempt_at = None;
            d.attempts = 0;
            self.report(self.inner.db.update_download(&d, self.now()));
            self.emit(TorrentEvent::DownloadsChanged);
            self.wake();
        }
    }

    pub fn cancel_download(&self, id: i64) {
        if let Some(mut d) = self.inner.db.download(id).ok().flatten()
            && d.state.is_active()
        {
            d.state = DownloadState::Cancelled;
            self.state().files_deadline.remove(&id);
            self.report(self.inner.db.update_download(&d, self.now()));
            self.emit(TorrentEvent::DownloadsChanged);
        }
    }

    pub fn remove_download(&self, id: i64) {
        self.report(self.inner.db.delete_download(id));
        self.emit(TorrentEvent::DownloadsChanged);
    }

    /// Enqueue search results (drawer "Download N torrents").
    pub fn download_results(
        &self,
        torrents: &[ProviderTorrent],
        media_id: Option<MediaId>,
        destination: Option<PathBuf>,
        selection: Option<FileSelection>,
        add_to_list: bool,
    ) {
        let s = self.settings_snapshot();
        let now = self.now();
        // D-37: the suggested new subfolder becomes the anime's folder, as for feed downloads.
        let assign = media_id
            .and_then(|id| self.destination(self.anime_lookup().anime(id), ""))
            .is_some_and(|(p, assign)| assign && destination.as_ref() == Some(&p));
        for t in torrents {
            let mut req =
                DownloadRequest::from_item(&t.item, media_id, None, DownloadOrigin::Search);
            req.destination = destination.clone();
            req.assign_folder = assign;
            req.file_selection = selection.clone();
            req.add_to_list = add_to_list && media_id.is_some();
            req.client = s.download.client;
            self.report(self.inner.db.enqueue_download(&req, now));
        }
        self.emit(TorrentEvent::DownloadsChanged);
        self.wake();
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
            let result = if job.state == DownloadState::AwaitingFiles {
                self.poll_files(&job).await
            } else {
                job.state = DownloadState::Fetching;
                self.report(self.inner.db.update_download(&job, now));
                self.emit(TorrentEvent::DownloadsChanged);
                self.run_job(&mut job).await
            };
            let now = self.now();
            if !matches!(result, Ok(JobStep::AwaitFiles)) {
                self.state().files_deadline.remove(&job.id);
            }
            match result {
                Ok(JobStep::AwaitFiles) => {
                    let first = job.state != DownloadState::AwaitingFiles;
                    // Cancelled while the client was asked: leave it cancelled.
                    if !first
                        && self
                            .inner
                            .db
                            .download(job.id)
                            .ok()
                            .flatten()
                            .is_none_or(|d| d.state != DownloadState::AwaitingFiles)
                    {
                        self.state().files_deadline.remove(&job.id);
                        continue;
                    }
                    if first {
                        // A wait left from before a cancel and a retry does not count.
                        self.state().files_deadline.remove(&job.id);
                    }
                    job.state = DownloadState::AwaitingFiles;
                    job.last_error = None;
                    // A `.torrent` has its files at once: look in this pass, then once a second.
                    job.next_attempt_at = Some(if first { now } else { now + 1 });
                    self.report(self.inner.db.update_download(&job, now));
                    if !first {
                        // Nothing the downloads list shows has changed.
                        continue;
                    }
                }
                Ok(JobStep::ClientStarting) => {
                    // Not a failed attempt: the job keeps its count and its place.
                    job.state = DownloadState::Queued;
                    job.next_attempt_at = Some(now + 1);
                    self.report(self.inner.db.update_download(&job, now));
                }
                Ok(JobStep::Done(message)) => {
                    job.state = DownloadState::HandedOff;
                    job.last_error = None;
                    job.next_attempt_at = None;
                    self.report(self.inner.db.update_download(&job, now));
                    self.on_handed_off(&job);
                    self.emit(TorrentEvent::Status(message.clone()));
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
                    self.report(self.inner.db.update_download(&job, now));
                    let message = format!("Torrent download error: {}", e.message());
                    self.emit(TorrentEvent::Status(message.clone()));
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

    pub(super) fn on_handed_off(&self, job: &DownloadRequest) {
        let reason = if job.origin == DownloadOrigin::Rule {
            "rule"
        } else {
            "downloaded"
        };
        let item = TorrentItem {
            title: job.title.clone(),
            info_hash: job.info_hash.clone(),
            source_id: job.source_id.clone(),
            ..Default::default()
        };
        self.archive_add(&[archive_entry(
            &item,
            job.media_id,
            job.episode,
            reason,
            self.now(),
        )]);
        // D-37: the created subfolder becomes the anime's folder only now.
        if job.assign_folder
            && let (Some(id), Some(dest)) = (job.media_id, &job.destination)
        {
            let store = self.inner.db.store();
            let mut u = store.get_anime_user(id).ok().flatten().unwrap_or_default();
            if u.folder.trim().is_empty() {
                u.folder = dest.to_string_lossy().into_owned();
                self.report(store.set_anime_user(id, &u));
            }
        }
        let mut st = self.state();
        st.marks.remove(&crate::feed::item_key(&item));
        st.pending.reexamine = true;
        drop(st);
        self.emit(TorrentEvent::ArchiveChanged);
    }

    pub(super) async fn run_job(&self, job: &mut DownloadRequest) -> Result<JobStep, JobError> {
        let s = self.settings_snapshot();
        if let Some(d) = &job.destination {
            if is_forbidden_destination(d) || !d.is_absolute() {
                return Err(JobError::Permanent(format!(
                    "destination invalid: {}",
                    d.display()
                )));
            }
            if job.client != ClientKind::External && std::fs::create_dir_all(d).is_err() {
                return Err(JobError::Permanent(format!(
                    "destination invalid: {}",
                    d.display()
                )));
            }
        }
        if job.magnet.is_none()
            && let Some(h) = &job.info_hash
            && job.client != ClientKind::External
        {
            job.magnet = Some(build_magnet(h, &job.title, &s.download.trackers));
        }
        match job.client {
            ClientKind::External => {
                let magnet = is_magnet(job, &s.download);
                let target = if magnet {
                    self.emit(TorrentEvent::Status(format!(
                        "Opening magnet link for \"{}\"...",
                        job.title
                    )));
                    job.magnet.clone().unwrap_or_else(|| job.link.clone())
                } else {
                    self.emit(TorrentEvent::Status(format!(
                        "Downloading \"{}\"...",
                        job.title
                    )));
                    self.fetch_torrent_file(job)
                        .await?
                        .0
                        .to_string_lossy()
                        .into_owned()
                };
                job.state = DownloadState::Adding;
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
                Ok(JobStep::Done(
                    if magnet {
                        "Found magnet link for the torrent file."
                    } else {
                        "Successfully downloaded the torrent file."
                    }
                    .into(),
                ))
            }
            kind => {
                let client = self
                    .client_for(kind)
                    .ok_or_else(|| JobError::Permanent("no client".into()))?;
                if !self.ensure_running(kind, client.as_ref()).await? {
                    return Ok(JobStep::ClientStarting);
                }
                let mut add = AddRequest {
                    magnet: job
                        .magnet
                        .clone()
                        .or_else(|| job.link.starts_with("magnet:").then(|| job.link.clone())),
                    filename: job.title.clone(),
                    destination: job.destination.clone(),
                    paused: false,
                    ..Default::default()
                };
                if add.magnet.is_none() {
                    let (path, meta) = self.fetch_torrent_file(job).await?;
                    add.torrent_file = std::fs::read(&path).ok();
                    job.info_hash = Some(meta);
                }
                job.state = DownloadState::Adding;
                let outcome = client.add(add).await.map_err(client_job_error)?;
                if job.file_selection.is_some()
                    && outcome == AddOutcome::Added
                    && job_hash(job).is_some()
                {
                    return Ok(JobStep::AwaitFiles);
                }
                Ok(JobStep::Done(ADDED.into()))
            }
        }
    }

    /// Start the client executable when configured and unreachable (15.1 "Start"). `false`: it
    /// was started and does not answer yet. The caller comes back on a later pass instead of
    /// waiting here (#256); after [`CLIENT_START_SECS`] the client counts as offline.
    pub(super) async fn ensure_running(
        &self,
        kind: ClientKind,
        client: &dyn ClientBackend,
    ) -> Result<bool, JobError> {
        // The client's own "could not connect" text says how to fix it (#35).
        let unreachable = match client.test().await {
            Ok(_) => {
                let mut st = self.state();
                if st.client_started.remove(&kind).is_some() {
                    st.client_offline_notified = false;
                }
                return Ok(true);
            }
            Err(ClientError::Auth) => {
                return Err(JobError::Permanent("invalid username or password".into()));
            }
            Err(ClientError::Unreachable(m)) => Some(m),
            Err(_) => None,
        };
        let now = self.now();
        let (path, started) = {
            let st = self.state();
            let path = match kind {
                ClientKind::QBittorrent => st.settings.clients.qbittorrent.path.clone(),
                ClientKind::Transmission => st.settings.clients.transmission.path.clone(),
                ClientKind::External => String::new(),
            };
            (path, st.client_started.get(&kind).copied())
        };
        let offline = |this: &Self| {
            let first = {
                let mut st = this.state();
                st.client_started.remove(&kind);
                !std::mem::replace(&mut st.client_offline_notified, true)
            };
            if first {
                this.emit(TorrentEvent::Notify(notify::client_offline(client.name())));
            }
            JobError::Transient(unreachable.clone().unwrap_or_else(|| {
                "could not contact torrent client, verify your settings or make sure it's running"
                    .into()
            }))
        };
        if path.trim().is_empty() {
            return Err(offline(self));
        }
        match started {
            Some(at) if now - at < CLIENT_START_SECS => Ok(false),
            Some(_) => Err(offline(self)),
            None => {
                let _ = self.inner.launcher.spawn(path.trim(), &[], false);
                self.state().client_started.insert(kind, now);
                Ok(false)
            }
        }
    }

    /// One look at the file list of a job in `AwaitingFiles` (14.8, #256): apply the selection
    /// when the client has the files, give up after [`FILES_TIMEOUT_SECS`]. Failures remove the
    /// torrent (D-40: keep data).
    pub(super) async fn poll_files(&self, job: &DownloadRequest) -> Result<JobStep, JobError> {
        let fail = |e: &str| JobError::Permanent(e.into());
        let client = self
            .client_for(job.client)
            .ok_or_else(|| fail("no client"))?;
        let (Some(hash), Some(sel)) = (job_hash(job), &job.file_selection) else {
            return Ok(JobStep::Done(ADDED.into()));
        };
        let now = self.now();
        let deadline = *self
            .state()
            .files_deadline
            .entry(job.id)
            .or_insert(now + FILES_TIMEOUT_SECS);
        let files = client.files(hash.clone()).await.unwrap_or_default();
        if files.is_empty() {
            if now < deadline {
                return Ok(JobStep::AwaitFiles);
            }
            let _ = client.remove(vec![hash], false).await;
            return Err(fail("Unable to retrieve torrent files (timeout)"));
        }
        self.select_files(client.as_ref(), &hash, sel, job.media_id, &files)
            .await?;
        Ok(JobStep::Done(ADDED.into()))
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
            return Err(fail("could not pause the torrent".into()));
        }
        let unwanted = match sel {
            FileSelection::Deselect(i) => Ok(i.clone()),
            FileSelection::Episodes(eps) => {
                let (media, data) = analyzer_media(self.inner.db.store(), media);
                smart_select(files, eps, &media, &data)
            }
        };
        let unwanted = match unwanted {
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
            return Err(fail("could not deselect files".into()));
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
            return Err(JobError::Permanent("no torrent link".into()));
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
        std::fs::create_dir_all(&dir).map_err(|e| JobError::Permanent(e.to_string()))?;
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
        std::fs::write(&path, &resp.body).map_err(|e| JobError::Permanent(e.to_string()))?;
        if !path.is_file() {
            return Err(JobError::Permanent("Torrent file doesn't exist".into()));
        }
        job.torrent_file = Some(path.clone());
        job.info_hash = Some(meta.info_hash.clone());
        Ok((path, meta.info_hash))
    }
}

const ADDED: &str = "Successfully added the torrent to the client.";

/// The info hash the client knows the job's torrent by.
fn job_hash(job: &DownloadRequest) -> Option<String> {
    job.info_hash
        .clone()
        .or_else(|| job.magnet.as_deref().and_then(extract_info_hash))
}

fn client_job_error(e: ClientError) -> JobError {
    match e {
        ClientError::Unreachable(m) | ClientError::Other(m) => JobError::Transient(m),
        ClientError::Auth => JobError::Permanent("invalid username or password".into()),
        ClientError::Rejected(m) => JobError::Permanent(m),
    }
}
