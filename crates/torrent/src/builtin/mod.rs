//! The built-in BitTorrent client (15.6, #361): librqbit inside Seiton, as a [`ClientBackend`].
//!
//! The `builtin_torrent` table says which torrents there are and what they should be doing. The
//! client calls only change those rows; one task ([`Builtin::run`]) owns the engine and makes it
//! follow them. So a call never waits for the engine, a restart is the same as any other pass,
//! and the engine runs only while a torrent needs it.

mod driver;
mod engine;
mod files;
mod storage;
#[cfg(test)]
mod tests;
mod video;

pub use engine::{Engine, EngineConfig};

use crate::clients::{
    AddOutcome, AddRequest, ClientBackend, ClientError, ClientFile, ClientResult, ClientTorrent,
    TorrentStatus,
};
use crate::magnet::extract_info_hash;
use crate::net::BoxFuture;
use crate::repo::{BuiltinTorrent, TorrentDb};
use crate::service::{Clock, TorrentEvent};
use crate::settings::BuiltinSettings;
use files::TorrentFiles;
use librqbit::ManagedTorrent;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::{Notify, watch};

/// "Unknown", as qBittorrent reports it.
const ETA_UNKNOWN: i64 = 8_640_000;
/// How long adding a torrent waits for the removal of the same one to finish.
const REMOVAL_WAIT: Duration = Duration::from_secs(10);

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
    /// What the engine has loaded, by hash: the live numbers for [`ClientBackend::list`].
    live: Mutex<HashMap<String, Arc<ManagedTorrent>>>,
    /// Removed torrents whose files are still to be cleaned up.
    removals: Mutex<Vec<Removal>>,
    /// Why the engine could not start.
    engine_error: Mutex<Option<String>>,
    wake: Notify,
    closed: AtomicBool,
    /// Whether [`Builtin::run`] is running.
    running: watch::Sender<bool>,
    /// Tests: stay on this computer and connect to these peers.
    local_peers: Option<Vec<SocketAddr>>,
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
                live: Mutex::default(),
                removals: Mutex::default(),
                engine_error: Mutex::default(),
                wake: Notify::new(),
                closed: AtomicBool::new(false),
                running: watch::Sender::new(false),
                local_peers,
            }),
        }
    }

    pub fn set_settings(&self, settings: BuiltinSettings) {
        let mut current = lock(&self.shared.settings);
        if *current != settings {
            *current = settings;
            drop(current);
            self.shared.wake.notify_one();
        }
    }

    /// Paths of files that are not complete. librqbit creates them at full length, so their size
    /// does not tell; the library scan must not take them for episodes.
    pub fn unfinished_files(&self) -> Vec<String> {
        let rows = self.shared.db.builtin_torrents().unwrap_or_default();
        rows.into_iter().flat_map(|t| t.unfinished).collect()
    }

    /// Mark the queue rows of finished torrents as done. Called when a torrent finishes and when
    /// a queue row is handed off, since either can be first.
    pub(crate) fn finish_downloads(&self) {
        let now = self.shared.clock.now();
        if (self.shared.db.finish_builtin_downloads(now)).is_ok_and(|n| n > 0) {
            let _ = self.shared.events.try_send(TorrentEvent::DownloadsChanged);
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

    async fn add_torrent(&self, req: AddRequest) -> ClientResult<AddOutcome> {
        let rejected = |e: &str| ClientError::Rejected(e.into());
        let files = req
            .torrent_file
            .as_deref()
            .map(TorrentFiles::read_new)
            .transpose()?;
        let hash = match (&files, &req.magnet) {
            (Some(f), _) => f.hash.clone(),
            (None, Some(m)) if librqbit::Magnet::parse(m).is_ok() => {
                extract_info_hash(m).ok_or_else(|| rejected("Invalid magnet link."))?
            }
            _ => return Err(rejected("Invalid magnet link.")),
        };
        let folder = req
            .destination
            .ok_or_else(|| rejected("No download folder."))?;
        self.removal_done(&hash).await?;
        if let Some(t) = self.row(&hash)?
            && !self.files_gone(&t)?
        {
            // Asked for again: an interrupted download goes on, a finished one stays as it is.
            if t.done_at.is_none() && (t.paused || t.error.is_some()) && !req.paused {
                self.edit(&hash, |t| {
                    t.paused = false;
                    t.error = None;
                })?;
            }
            return Ok(AddOutcome::AlreadyExists);
        }
        let mut torrent = BuiltinTorrent {
            hash,
            name: req.filename,
            magnet: req.magnet,
            folder,
            paused: req.paused,
            added_at: self.shared.clock.now(),
            ..Default::default()
        };
        if let Some(f) = &files {
            f.describe(&mut torrent);
        }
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

    /// Where the engine keeps the parts of files that are not videos.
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
            files: self.torrent_files(hash)?,
            torrent,
            delete_files,
        };
        // Before the row goes, so that adding it again waits for the files.
        lock(&self.shared.removals).push(removal);
        let deleted = self.shared.db.delete_builtin_torrent(hash);
        if deleted.is_err() {
            lock(&self.shared.removals).retain(|r| r.torrent.hash != hash);
        }
        self.shared.wake.notify_one();
        deleted.map_err(store_error)
    }

    fn set_wanted(&self, hash: &str, indices: &[u32], wanted: bool) -> ClientResult<()> {
        let files = self
            .torrent_files(hash)?
            .ok_or_else(|| ClientError::Other("The file list is not known yet.".into()))?;
        let mut any_left = true;
        self.edit(hash, |t| {
            let mut unwanted = t.unwanted.clone();
            unwanted.retain(|i| !indices.contains(i));
            if !wanted {
                unwanted.extend(indices);
            }
            any_left = files.wanted(&unwanted).next().is_some();
            if any_left {
                files.select(t, unwanted);
            }
        })?;
        if any_left {
            Ok(())
        } else {
            Err(ClientError::Rejected("No files are selected.".into()))
        }
    }

    fn torrents(&self) -> ClientResult<Vec<ClientTorrent>> {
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
        let error = lock(&self.shared.engine_error).clone();
        Box::pin(async move { error.map_or(Ok(Engine::version()), |e| Err(ClientError::Other(e))) })
    }

    fn add(&self, req: AddRequest) -> BoxFuture<'_, ClientResult<AddOutcome>> {
        Box::pin(self.add_torrent(req))
    }

    fn exists(&self, hash: String) -> BoxFuture<'_, ClientResult<bool>> {
        Box::pin(async move { Ok(self.row(&hash.to_lowercase())?.is_some()) })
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
        Box::pin(async move { self.set_wanted(&hash.to_lowercase(), &indices, priority > 0) })
    }

    fn name(&self) -> &'static str {
        "Built-in"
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
        content_path: files::content_path(t).to_string_lossy().into_owned(),
    }
}

/// Whether a finished torrent has seeded enough (#361).
fn stop_seeding(s: &BuiltinSettings, uploaded: u64, size: u64, watched: bool) -> bool {
    let ratio_reached = s
        .seed_ratio_percent
        .is_some_and(|p| u128::from(uploaded) * 100 >= u128::from(size) * u128::from(p));
    ratio_reached || (s.seed_until_watched && watched)
}
