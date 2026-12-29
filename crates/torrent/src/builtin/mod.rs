//! The built-in BitTorrent client (15.6, #361): librqbit inside Seiton, as a [`ClientBackend`].
//!
//! The `builtin_torrent` table says which torrents there are and what they should be doing. The
//! client calls only change those rows, and delete resume data that no longer holds; one task
//! ([`Builtin::run`]) owns the engine and makes it follow them. So a call never waits for the
//! engine, a restart is the same as any other pass, and the engine runs only while a torrent
//! needs it.

mod driver;
mod engine;
mod files;
mod proxy;
mod storage;
pub mod stream;
#[cfg(test)]
mod tests;
mod video;

pub use engine::{Engine, EngineConfig};
pub use proxy::Socks5;
pub use stream::{StreamHandle, StreamStats};

/// One downloading file in the built-in client ready to stream (#398, #399).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadingFile {
    pub hash: String,
    pub file_index: usize,
    pub file_name: String,
    pub file_size: u64,
    pub release_name: String,
}

use crate::clients::{
    AddOutcome, AddRequest, ClientBackend, ClientError, ClientFile, ClientResult, ClientTorrent,
    PreloadOf, TorrentStatus,
};
use crate::magnet::extract_info_hash;
use crate::model::MediaId;
use crate::net::{BoxFuture, Http, HttpError, HttpRequest, HttpResponse, ReqwestHttp};
use crate::repo::{BuiltinTorrent, Preload, TorrentDb};
use crate::service::{Clock, TorrentEvent};
use crate::settings::BuiltinSettings;
use engine::Cut;
use files::{NONE_CHOSEN, TorrentFiles};
use librqbit::ManagedTorrent;
use proxy::Route;
use seiton_store::settings::ProxySettings;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;
use tokio::sync::{Notify, watch};

/// "Unknown", as qBittorrent reports it.
const ETA_UNKNOWN: i64 = 8_640_000;
/// How long adding a torrent waits for the removal of the same one to finish.
const REMOVAL_WAIT: Duration = Duration::from_secs(10);
/// A preload nobody played goes after this long (#415).
const PRELOAD_KEEP_SECS: i64 = 86_400;
/// Downloads stop with this much room left on their drive. On a full one nothing else can save
/// its files either, and Windows itself runs out of memory when it cannot grow its page file.
const KEEP_FREE: u64 = 512 * 1024 * 1024;

/// The bytes left on the drive of a folder, or `None` when that is unknown.
pub type FreeSpace = fn(&Path) -> Option<u64>;

/// The built-in client. Cheap to clone.
#[derive(Clone)]
pub struct Builtin {
    shared: Arc<Shared>,
}

struct Shared {
    db: TorrentDb,
    clock: Arc<dyn Clock>,
    events: async_channel::Sender<TorrentEvent>,
    state_dir: PathBuf,
    settings: Mutex<BuiltinSettings>,
    network: Mutex<Network>,
    /// `network.route` is another one.
    route_changed: Notify,
    /// What the engine has loaded, by hash: the live numbers for [`ClientBackend::list`].
    live: Mutex<HashMap<String, Arc<ManagedTorrent>>>,
    /// Active librqbit session for reading per-piece bitfields while streaming (#412).
    session: Mutex<Option<Arc<librqbit::Session>>>,
    /// Removed torrents whose files are still to be cleaned up. Their rows are gone.
    removals: Mutex<Vec<Removal>>,
    /// Why the engine could not start, while a torrent needs it.
    engine_error: Mutex<Option<String>>,
    wake: Notify,
    closed: AtomicBool,
    /// Whether [`Builtin::run`] is running.
    running: watch::Sender<bool>,
    /// See [`Builtin::set_free_space`].
    free_space: OnceLock<FreeSpace>,
    /// Tests: stay on this computer and connect to these peers.
    local_peers: Option<Vec<SocketAddr>>,
}

#[derive(Default)]
struct Network {
    /// `None` until the app has said it: the engine must not start before that.
    route: Option<Route>,
    /// For the engine that was started last.
    cut: Option<Cut>,
}

#[derive(Clone)]
struct Removal {
    torrent: BuiltinTorrent,
    files: Option<TorrentFiles>,
    delete_files: bool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn store_error(e: seiton_store::StoreError) -> ClientError {
    ClientError::Other(e.to_string())
}

impl Builtin {
    /// `state_dir` holds the engine's resume data and DHT table.
    pub fn new(
        db: TorrentDb,
        clock: Arc<dyn Clock>,
        events: async_channel::Sender<TorrentEvent>,
        state_dir: PathBuf,
        settings: BuiltinSettings,
    ) -> Self {
        Self::build(db, clock, events, state_dir, settings, None)
    }

    fn build(
        db: TorrentDb,
        clock: Arc<dyn Clock>,
        events: async_channel::Sender<TorrentEvent>,
        state_dir: PathBuf,
        settings: BuiltinSettings,
        local_peers: Option<Vec<SocketAddr>>,
    ) -> Self {
        Builtin {
            shared: Arc::new(Shared {
                db,
                clock,
                events,
                state_dir,
                settings: Mutex::new(settings),
                network: Mutex::default(),
                route_changed: Notify::new(),
                live: Mutex::default(),
                session: Mutex::default(),
                removals: Mutex::default(),
                engine_error: Mutex::default(),
                wake: Notify::new(),
                closed: AtomicBool::new(false),
                running: watch::Sender::new(false),
                free_space: OnceLock::new(),
                local_peers,
            }),
        }
    }

    /// How to tell the room left on a drive; without it only a full one stops a download.
    pub fn set_free_space(&self, free_space: FreeSpace) {
        let _ = self.shared.free_space.set(free_space);
    }

    /// Whether downloads to `folder` have to stop.
    fn out_of_room(&self, folder: &Path) -> bool {
        let free = self.shared.free_space.get().and_then(|free| free(folder));
        free.is_some_and(|free| free < KEEP_FREE)
    }

    pub fn set_settings(&self, settings: BuiltinSettings) {
        let mut current = lock(&self.shared.settings);
        if *current != settings {
            *current = settings;
            drop(current);
            self.shared.wake.notify_one();
        }
    }

    /// The client's proxy, password included (#392): see [`BuiltinProxy::effective`]. The engine
    /// does not start before the first call. A change ends its traffic before this returns; the
    /// driver then starts another engine.
    ///
    /// [`BuiltinProxy::effective`]: crate::settings::BuiltinProxy::effective
    pub fn set_proxy(&self, proxy: &ProxySettings) {
        let route = Some(Route::new(proxy));
        let mut network = lock(&self.shared.network);
        if network.route != route {
            network.route = route;
            if let Some(cut) = network.cut.take() {
                cut();
            }
            drop(network);
            self.shared.route_changed.notify_waiters();
            // Before that, a wake would only skip the delay of `run`.
            if *self.shared.running.borrow() {
                self.shared.wake.notify_one();
            }
        }
    }

    /// Why nothing of the client may use the network.
    pub(crate) fn blocked(&self) -> Option<&'static str> {
        match lock(&self.shared.network).route {
            Some(Route::Blocked(why)) => Some(why),
            _ => None,
        }
    }

    /// Fetch what the client needs from a site, such as a `.torrent`, the way its own traffic
    /// goes; `direct` is asked for the transport when that is without a proxy. It starts over when
    /// the proxy changes, and waits until there is a first one.
    pub(crate) async fn fetch(
        &self,
        direct: impl Fn() -> Arc<dyn Http>,
        req: HttpRequest,
    ) -> Result<HttpResponse, HttpError> {
        loop {
            let mut changed = std::pin::pin!(self.shared.route_changed.notified());
            // Before the route is read, so a change between the two is not lost.
            changed.as_mut().enable();
            let route = lock(&self.shared.network).route.clone();
            let http: Arc<dyn Http> = match &route {
                Some(Route::Direct) => direct(),
                Some(Route::Socks5(proxy)) => Arc::new(ReqwestHttp::through(proxy)?),
                Some(Route::Blocked(why)) => return Err(HttpError::Other((*why).into())),
                None => {
                    changed.await;
                    continue;
                }
            };
            tokio::select! {
                biased;
                _ = changed => {}
                got = http.send(req.clone()) => return got,
            }
        }
    }

    /// Paths of files that are not complete. librqbit creates them at full length, so their size
    /// does not tell; the library scan must not take them for episodes.
    pub fn unfinished_files(&self) -> Vec<String> {
        // Locked while the rows are read: a removed torrent is in one of the two until its files
        // are cleaned up.
        let removals = lock(&self.shared.removals);
        let rows = self.shared.db.builtin_torrents().unwrap_or_default();
        let removed = removals.iter().map(|r| r.torrent.clone());
        rows.into_iter()
            .chain(removed)
            .flat_map(|t| t.unfinished)
            .collect()
    }

    pub(crate) fn engine_error(&self) -> Option<String> {
        lock(&self.shared.engine_error).clone()
    }

    /// Mark the queue rows of finished torrents as done. Called when a torrent finishes and when
    /// a queue row is handed off, since either can be first.
    pub(crate) fn finish_downloads(&self) {
        let now = self.shared.clock.now();
        if (self.shared.db.finish_builtin_downloads(now)).is_ok_and(|n| n > 0) {
            let _ = self.shared.events.try_send(TorrentEvent::DownloadsChanged);
        }
    }

    /// Find a currently downloading built-in torrent file matching `(media_id, episode)` (#399).
    /// `queued`: the episodes the queue row of a torrent (by hash) is for, `None` when unknown.
    pub fn find_downloading_file(
        &self,
        media_id: MediaId,
        episode: u32,
        queued: impl Fn(&str) -> Option<Vec<u32>>,
    ) -> Option<DownloadingFile> {
        let rows = self.shared.db.builtin_torrents().ok()?;
        for t in rows {
            if t.done_at.is_some()
                || t.error.is_some()
                || t.preload.is_some()
                || t.media_id != Some(media_id)
            {
                continue;
            }
            let Ok(Some(files)) = self.torrent_files(&t.hash) else {
                continue;
            };
            let list = files.client_files();
            if list.is_empty() {
                continue;
            }
            // The queue row knows the episode of a release numbered across seasons; its file name
            // does not. Without one, a sole file still has to name the episode: episode 5 is
            // never played for 6.
            let sole = (list.len() == 1).then(|| queued(&t.hash)).flatten();
            let matched = match sole {
                Some(episodes) => episodes.contains(&episode).then(|| &list[0]),
                None => list.iter().find(|f| {
                    let name = f.path.rsplit('/').next().unwrap_or(&f.path);
                    filename_matches_episode(name, episode)
                        || (list.len() == 1 && filename_matches_episode(&t.name, episode))
                }),
            };
            if let Some(f) = matched {
                let file_name = f.path.rsplit('/').next().unwrap_or(&f.path).to_string();
                return Some(DownloadingFile {
                    hash: t.hash,
                    file_index: f.index as usize,
                    file_name,
                    file_size: f.size,
                    release_name: t.name,
                });
            }
        }
        None
    }

    /// Open a local HTTP Range stream for `file_index` of torrent `hash` (#398, #399).
    /// Ensures the file is selected and unpaused, waits briefly for the engine to load it, and
    /// returns a [`StreamHandle`] bound to `127.0.0.1`.
    pub async fn open_stream(&self, hash: &str, file_index: usize) -> ClientResult<StreamHandle> {
        let key = hash.to_ascii_lowercase();
        let file_name = self
            .torrent_files(&key)?
            .and_then(|files| {
                files
                    .client_files()
                    .into_iter()
                    .find(|f| f.index as usize == file_index)
                    .map(|f| f.path.rsplit('/').next().unwrap_or(&f.path).to_string())
            })
            .unwrap_or_else(|| format!("episode-{file_index}.mkv"));

        // Make sure the torrent is unpaused and this file is wanted (important for batches, #399).
        if let Some(row) = self.row(&key)? {
            let idx = file_index as u32;
            if row.paused || row.unwanted.contains(&idx) {
                let _ = self.edit(&key, |t| {
                    t.paused = false;
                    t.unwanted.retain(|&u| u != idx && u != NONE_CHOSEN);
                });
            }
        }

        // Wait up to 10s for the driver to mount the torrent into `shared.live`.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let handle = loop {
            if let Some(h) = lock(&self.shared.live).get(&key).cloned() {
                break h;
            }
            if let Some(err) = self.engine_error() {
                return Err(ClientError::Other(err));
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(ClientError::Other(
                    "Torrent is not active in the built-in client yet.".into(),
                ));
            }
            self.shared.wake.notify_one();
            tokio::time::sleep(Duration::from_millis(100)).await;
        };

        let session = lock(&self.shared.session).clone();
        StreamHandle::start(handle, session, file_index, file_name).await
    }

    /// Let the torrent that is watched go on when it is paused.
    pub(crate) fn resume_stream(&self, hash: &str) {
        let hash = hash.to_ascii_lowercase();
        if let Ok(Some(t)) = self.row(&hash)
            && t.paused
            && t.done_at.is_none()
        {
            let _ = self.edit(&hash, |t| t.paused = false);
        }
    }

    /// Stop [`Self::run`] and wait until the engine wrote its resume data.
    pub async fn close(&self) {
        self.shared.closed.store(true, Ordering::Release);
        self.shared.wake.notify_one();
        let mut running = self.shared.running.subscribe();
        let _ = running.wait_for(|r| !r).await;
    }

    fn row(&self, hash: &str) -> ClientResult<Option<BuiltinTorrent>> {
        self.shared.db.builtin_torrent(hash).map_err(store_error)
    }

    /// The file list, `None` until a magnet's metadata arrived.
    fn torrent_files(&self, hash: &str) -> ClientResult<Option<TorrentFiles>> {
        let bytes = self
            .shared
            .db
            .builtin_torrent_file(hash)
            .map_err(store_error)?;
        bytes.map(|b| TorrentFiles::read(&b)).transpose()
    }

    fn edit(&self, hash: &str, edit: impl FnOnce(&mut BuiltinTorrent)) -> ClientResult<()> {
        self.shared
            .db
            .edit_builtin_torrent(hash, edit)
            .map_err(store_error)?;
        self.shared.wake.notify_one();
        Ok(())
    }

    /// [`Self::edit`] for a change that looks at the disk. A drive that has to wake up must not
    /// keep the database busy, so that is done before, again when the row changed meanwhile.
    fn change(
        &self,
        hash: &str,
        change: impl Fn(&TorrentFiles, &mut BuiltinTorrent),
    ) -> ClientResult<()> {
        loop {
            let (Some(files), Some(before)) = (self.torrent_files(hash)?, self.row(hash)?) else {
                return Err(ClientError::Other("The file list is not known yet.".into()));
            };
            let mut after = before.clone();
            change(&files, &mut after);
            if files.wanted(&after.unwanted).next().is_none() {
                return Err(ClientError::Rejected("No files are selected.".into()));
            }
            let mut unchanged = false;
            self.edit(hash, |row| {
                unchanged = *row == before;
                if unchanged {
                    *row = after;
                }
            })?;
            if unchanged {
                return Ok(());
            }
        }
    }

    /// Fetch the first half of an episode that may be watched next (#415). It is no download of the
    /// user until [`Self::add_torrent`] is called for the same torrent.
    pub(crate) async fn preload(&self, req: AddRequest, preload: Preload) -> ClientResult<()> {
        self.add_row(req, Some(preload)).await.map(|_| ())
    }

    /// The preload of an episode.
    pub(crate) fn preloaded(&self, id: MediaId, episode: u32) -> Option<BuiltinTorrent> {
        let rows = self.shared.db.builtin_torrents().ok()?;
        rows.into_iter().find(|t| {
            t.media_id == Some(id) && t.preload.as_ref().is_some_and(|p| p.episode == episode)
        })
    }

    /// The episode the torrent `hash` is the preload of.
    pub(crate) fn preload_of(&self, hash: &str) -> Option<(MediaId, u32)> {
        let t = self.row(&hash.to_lowercase()).ok()??;
        Some((t.media_id?, t.preload?.episode))
    }

    /// Let a preload wait while the episode that plays needs the connection.
    pub(crate) fn pause_preload(&self, id: MediaId, episode: u32, paused: bool) {
        if let Some(t) = self.preloaded(id, episode)
            && t.paused != (paused || t.half_done())
        {
            let _ = self.edit(&t.hash, |t| {
                if t.preload.is_some() {
                    t.paused = paused || t.half_done();
                }
            });
        }
    }

    async fn add_torrent(&self, req: AddRequest) -> ClientResult<AddOutcome> {
        self.add_row(req, None).await
    }

    async fn add_row(&self, req: AddRequest, preload: Option<Preload>) -> ClientResult<AddOutcome> {
        let rejected = |e: &str| ClientError::Rejected(e.into());
        let files = req
            .torrent_file
            .as_deref()
            .map(TorrentFiles::read_new)
            .transpose()?;
        let hash = match (&files, &req.magnet) {
            (Some(f), _) => f.hash.clone(),
            // The hash the engine will know it by, which must be the one of the queue row too.
            (None, Some(m)) => librqbit::Magnet::parse(m)
                .ok()
                .and_then(|m| Some(m.as_id20()?.as_string()))
                .filter(|hash| extract_info_hash(m).as_ref() == Some(hash))
                .ok_or_else(|| rejected("Invalid magnet link."))?,
            _ => return Err(rejected("Invalid magnet link.")),
        };
        let folder = req
            .destination
            .ok_or_else(|| rejected("No download folder."))?;
        self.removal_done(&hash).await?;
        let mut before = self.row(&hash)?;
        if preload.is_some() && before.is_some() {
            return Ok(AddOutcome::AlreadyExists);
        }
        let mut promoted = before.as_ref().is_some_and(|t| t.preload.is_some());
        if promoted && before.as_ref().is_some_and(|t| t.folder != folder) {
            self.remove_torrent(&hash, false)?;
            self.removal_done(&hash).await?;
            (before, promoted) = (None, false);
        }
        if let Some(t) = &before
            && (req.choose_files || !self.files_gone(t)?)
        {
            if !req.choose_files {
                self.choose_all(&hash)?;
            }
            // Asked for again: an interrupted download goes on, a finished one stays as it is.
            self.edit(&hash, |t| {
                if t.preload.take().is_some() {
                    t.added_at = self.shared.clock.now();
                }
                // With a choice to come, `choose` sets it.
                if !req.choose_files {
                    t.media_id = req.media_id.or(t.media_id);
                }
                if t.done_at.is_none() && !req.paused {
                    t.paused = false;
                    t.error = None;
                }
            })?;
            // A preload was nobody's torrent: cancelling the download removes it.
            return Ok(if promoted {
                AddOutcome::Added
            } else {
                AddOutcome::AlreadyExists
            });
        }
        let before = before.unwrap_or_default();
        let mut torrent = BuiltinTorrent {
            hash,
            // Broken files of the earlier one are not the user's.
            existing: before.existing,
            unfinished: before.unfinished,
            name: req.filename,
            magnet: req.magnet,
            media_id: req.media_id,
            folder,
            paused: req.paused,
            unwanted: if req.choose_files {
                vec![NONE_CHOSEN]
            } else {
                Vec::new()
            },
            added_at: self.shared.clock.now(),
            preload,
            ..Default::default()
        };
        if let Some(f) = &files {
            f.describe(&mut torrent);
        }
        // That of an earlier one with this hash says nothing about these files.
        self.check_again(&mut torrent);
        self.shared
            .db
            .add_builtin_torrent(&torrent, req.torrent_file.as_deref())
            .map_err(store_error)?;
        self.shared.wake.notify_one();
        Ok(AddOutcome::Added)
    }

    /// A finished torrent whose files were moved or deleted: adding it downloads it again.
    fn files_gone(&self, t: &BuiltinTorrent) -> ClientResult<bool> {
        if t.done_at.is_none() {
            return Ok(false);
        }
        let files = self.torrent_files(&t.hash)?;
        Ok(files.is_some_and(|f| !f.missing(t).is_empty()))
    }

    /// Where the engine keeps the parts of files nobody wants.
    fn parts_dir(&self, hash: &str) -> PathBuf {
        let dir = self.shared.state_dir.join("parts").join(hash);
        std::path::absolute(&dir).unwrap_or(dir)
    }

    async fn removal_done(&self, hash: &str) -> ClientResult<()> {
        let pending = || {
            lock(&self.shared.removals)
                .iter()
                .any(|r| r.torrent.hash == hash)
        };
        let wait = async {
            while pending() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        tokio::time::timeout(REMOVAL_WAIT, wait)
            .await
            .map_err(|_| ClientError::Other("The torrent is still being removed.".into()))
    }

    fn remove_torrent(&self, hash: &str, delete_files: bool) -> ClientResult<()> {
        let Some(torrent) = self.row(hash)? else {
            return Ok(());
        };
        let removal = Removal {
            files: match self.torrent_files(hash) {
                // Refused by now: the torrent can still go, but its files stay.
                Err(ClientError::Rejected(_)) => None,
                files => files?,
            },
            torrent,
            delete_files,
        };
        // Locked until the row is gone too: the driver would load what it cleaned up again, and
        // adding it again waits for the files.
        let mut removals = lock(&self.shared.removals);
        self.shared
            .db
            .delete_builtin_torrent(hash)
            .map_err(store_error)?;
        removals.push(removal);
        drop(removals);
        self.shared.wake.notify_one();
        Ok(())
    }

    /// Delete the engine's resume data, which it believes without reading the files. The driver
    /// loads a torrent without it again, with a full check. Before the row changes, so nothing
    /// ever sees the new row with the old data.
    fn check_again(&self, t: &mut BuiltinTorrent) {
        if let Err(e) = std::fs::remove_file(self.resume_data(&t.hash))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!("could not delete the resume data of {}: {e}", t.hash);
        }
        t.have = 0;
    }

    /// Want these files too. Of those the user moved or deleted only these come back.
    fn want(&self, files: &TorrentFiles, t: &mut BuiltinTorrent, chosen: impl Fn(u32) -> bool) {
        let mut unwanted = t.unwanted.clone();
        if t.folder.is_dir() {
            unwanted.extend(files.missing(t));
        }
        files.select(t, unwanted.clone());
        unwanted.retain(|i| !chosen(*i));
        if files.starts_over(t, &unwanted) {
            self.check_again(t);
        }
        files.select(t, unwanted);
    }

    /// Download these files too, next to the ones chosen before.
    pub(crate) fn choose(
        &self,
        hash: &str,
        indices: &[u32],
        media_id: Option<MediaId>,
    ) -> ClientResult<()> {
        self.change(hash, |files, t| {
            self.want(files, t, |i| indices.contains(&i));
            t.media_id = media_id.or(t.media_id);
            if t.done_at.is_none() {
                t.paused = false;
                t.error = None;
            }
        })
    }

    /// Download every file, also the ones left out before.
    fn choose_all(&self, hash: &str) -> ClientResult<()> {
        let mut known = false;
        self.edit(hash, |t| {
            known = t.has_metadata;
            t.unwanted.retain(|i| *i != NONE_CHOSEN);
        })?;
        if known {
            self.change(hash, |files, t| self.want(files, t, |_| true))?;
        }
        Ok(())
    }

    /// Remove a torrent of which no file was ever chosen: its choice failed or was cancelled.
    /// One with files is what an earlier download asked for, and stays.
    pub(crate) fn remove_unchosen(&self, hash: &str) {
        let hash = hash.to_lowercase();
        if let Ok(Some(t)) = self.row(&hash)
            && none_chosen(&t)
        {
            // The engine never wrote any of its files: what is there by now is the user's.
            let _ = self.edit(&hash, |t| t.unfinished.clear());
            let _ = self.remove_torrent(&hash, false);
        }
    }

    /// Torrents of which no file was ever chosen.
    pub(crate) fn unchosen(&self) -> Vec<String> {
        let mut rows = self.shared.db.builtin_torrents().unwrap_or_default();
        rows.retain(none_chosen);
        rows.into_iter().map(|t| t.hash).collect()
    }

    pub(crate) fn torrents(&self) -> ClientResult<Vec<ClientTorrent>> {
        let rows = self.shared.db.builtin_torrents().map_err(store_error)?;
        let live = lock(&self.shared.live);
        Ok(rows
            .iter()
            .map(|t| client_torrent(t, live.get(&t.hash).map(|h| h.stats()).as_ref()))
            .collect())
    }
}

impl ClientBackend for Builtin {
    fn test(&self) -> BoxFuture<'_, ClientResult<String>> {
        let error = self.engine_error();
        Box::pin(async move { error.map_or(Ok(Engine::version()), |e| Err(ClientError::Other(e))) })
    }

    fn add(&self, req: AddRequest) -> BoxFuture<'_, ClientResult<AddOutcome>> {
        Box::pin(self.add_torrent(req))
    }

    fn exists(&self, hash: String) -> BoxFuture<'_, ClientResult<bool>> {
        Box::pin(async move {
            let row = self.row(&hash.to_lowercase())?;
            Ok(row.is_some_and(|t| t.preload.is_none()))
        })
    }

    fn list(&self) -> BoxFuture<'_, ClientResult<Vec<ClientTorrent>>> {
        Box::pin(async move { self.torrents() })
    }

    fn pause(&self, hashes: Vec<String>) -> BoxFuture<'_, ClientResult<()>> {
        Box::pin(async move {
            hashes
                .iter()
                .try_for_each(|h| self.edit(&h.to_lowercase(), |t| t.paused = true))
        })
    }

    fn resume(&self, hashes: Vec<String>) -> BoxFuture<'_, ClientResult<()>> {
        Box::pin(async move {
            hashes.iter().try_for_each(|h| {
                self.edit(&h.to_lowercase(), |t| {
                    t.paused = false;
                    t.error = None;
                })
            })
        })
    }

    fn remove(&self, hashes: Vec<String>, delete_files: bool) -> BoxFuture<'_, ClientResult<()>> {
        Box::pin(async move {
            hashes
                .iter()
                .try_for_each(|h| self.remove_torrent(&h.to_lowercase(), delete_files))
        })
    }

    fn files(&self, hash: String) -> BoxFuture<'_, ClientResult<Vec<ClientFile>>> {
        Box::pin(async move {
            let files = self.torrent_files(&hash.to_lowercase())?;
            Ok(files.map(|f| f.client_files()).unwrap_or_default())
        })
    }

    fn set_file_priority(
        &self,
        hash: String,
        indices: Vec<u32>,
        priority: u8,
    ) -> BoxFuture<'_, ClientResult<()>> {
        Box::pin(async move {
            self.change(&hash.to_lowercase(), |files, t| {
                if priority > 0 {
                    self.want(files, t, |i| indices.contains(&i));
                } else {
                    files.select(t, [&t.unwanted[..], &indices].concat());
                }
            })
        })
    }

    fn name(&self) -> &'static str {
        "Built-in"
    }
}

/// Whether the files are still to be chosen ([`AddRequest::choose_files`]).
fn none_chosen(t: &BuiltinTorrent) -> bool {
    if t.has_metadata {
        // The files there are to choose from are never empty.
        t.size == 0
    } else {
        t.unwanted.contains(&NONE_CHOSEN)
    }
}

/// The row decides, not the engine: it is what the torrent is on its way to.
fn status(t: &BuiltinTorrent) -> TorrentStatus {
    match (t.paused, t.done_at.is_some()) {
        (true, true) => TorrentStatus::Stopped,
        _ if t.error.is_some() => TorrentStatus::Other,
        (true, false) => TorrentStatus::Paused,
        (false, true) => TorrentStatus::Seeding,
        (false, false) => TorrentStatus::Downloading,
    }
}

fn client_torrent(t: &BuiltinTorrent, stats: Option<&librqbit::TorrentStats>) -> ClientTorrent {
    let have = stats
        .and_then(|s| files::have(t, &s.file_progress))
        .unwrap_or(t.have);
    let live = stats.and_then(|s| s.live.as_ref()).filter(|_| !t.paused);
    let download_speed = live.map_or(0, |l| l.download_speed.as_bytes());
    let left = t.size.saturating_sub(have);
    ClientTorrent {
        name: t.name.clone(),
        hash: t.hash.clone(),
        size: t.size,
        progress: if t.done_at.is_some() {
            1.0
        } else if t.size == 0 {
            0.0
        } else {
            (have as f64 / t.size as f64).min(1.0)
        },
        download_speed,
        upload_speed: live.map_or(0, |l| l.upload_speed.as_bytes()),
        eta: if t.done_at.is_some() {
            0
        } else {
            left.checked_div(download_speed)
                .map_or(ETA_UNKNOWN, |s| (s as i64).min(ETA_UNKNOWN))
        },
        seeds: live.map_or(0, |l| i64::from(l.snapshot.peer_stats.live)),
        status: status(t),
        error: t.error.clone(),
        content_path: files::content_path(t).to_string_lossy().into_owned(),
        preload: (t.preload.as_ref().zip(t.media_id)).map(|(p, media_id)| PreloadOf {
            media_id,
            episode: p.episode,
        }),
    }
}

/// Whether a finished torrent has seeded enough (#361).
fn stop_seeding(s: &BuiltinSettings, uploaded: u64, size: u64, watched: bool) -> bool {
    let ratio_reached = s
        .seed_ratio_percent
        .is_some_and(|p| u128::from(uploaded) * 100 >= u128::from(size) * u128::from(p));
    ratio_reached || (s.seed_until_watched && watched)
}

/// Whether `name` parses as containing `episode` (handling single episodes and multi-episode
/// ranges like `05-06`, #399).
fn filename_matches_episode(name: &str, episode: u32) -> bool {
    let parsed = seiton_parse::parse(name);
    let nums: Vec<u32> = parsed
        .episode_number
        .iter()
        .filter_map(|s| s.parse::<u32>().ok())
        .collect();
    match nums.as_slice() {
        [] => false,
        [n] => *n == episode,
        [first, last, ..] if first <= last => (*first..=*last).contains(&episode),
        _ => nums.contains(&episode),
    }
}

#[cfg(test)]
mod episode_match_tests {
    use super::*;

    #[test]
    fn single_file_never_matches_wrong_episode() {
        let ep5 = "[SubsPlease] Sousou no Frieren - 05 (1080p) [ABCDEF01].mkv";
        assert!(filename_matches_episode(ep5, 5));
        assert!(!filename_matches_episode(ep5, 6));
        assert!(!filename_matches_episode(ep5, 1));
    }

    #[test]
    fn multi_episode_range_matches_inclusive() {
        let range = "[SubsPlease] Show - 05-06 (1080p).mkv";
        assert!(filename_matches_episode(range, 5));
        assert!(filename_matches_episode(range, 6));
        assert!(!filename_matches_episode(range, 7));
    }
}
