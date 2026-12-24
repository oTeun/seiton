//! The task that owns the engine and makes it follow the `builtin_torrent` rows.

use super::files::{self, TorrentFiles};
use super::storage::VideoStorage;
use super::{Builtin, Engine, EngineConfig, Removal, lock, stop_seeding};
use crate::clients::{ClientResult, ClientTorrent};
use crate::notify;
use crate::repo::BuiltinTorrent;
use crate::service::TorrentEvent;
use crate::settings::BuiltinSettings;
use librqbit::api::TorrentIdOrHash;
use librqbit::storage::StorageFactoryExt;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ManagedTorrent, Session, TorrentStats,
    TorrentStatsState,
};
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio::time::Instant;

/// Downloads of the last run go on this long after the start, behind the app's first frame.
const START_DELAY: Duration = Duration::from_secs(3);
/// How often the engine is looked at while something downloads, and otherwise.
const FAST: Duration = Duration::from_secs(1);
const SLOW: Duration = Duration::from_secs(10);
/// The engine stops after this long without a torrent to download or seed.
const IDLE: Duration = Duration::from_secs(60);
const RETRY: Duration = Duration::from_secs(60);
/// Progress is only for showing and the seed ratio, so it is not written at every look.
const SAVE_EVERY: Duration = Duration::from_secs(30);
/// Quitting: librqbit's `stop` is done at its first await and then only sleeps, and the resume
/// data is written by a task that ends once the session is dropped.
const QUIT_STOP: Duration = Duration::from_millis(300);
const QUIT_FLUSH: Duration = Duration::from_millis(200);

/// The part of the settings the engine is started with; the rest applies while it runs.
#[derive(Clone, PartialEq, Eq)]
struct StartedWith {
    port: u16,
    upnp: bool,
    max_peers: u32,
}

impl StartedWith {
    fn new(s: &BuiltinSettings) -> Self {
        StartedWith {
            port: s.listen_port,
            upnp: s.upnp,
            max_peers: s.max_peers,
        }
    }
}

struct Loaded {
    handle: Arc<ManagedTorrent>,
    files: TorrentFiles,
    /// See [`VideoStorage::fake`].
    fake: Arc<OnceLock<usize>>,
    upload: UploadMeter,
    saved_at: Instant,
}

/// Uploaded bytes over all sessions: librqbit's counter starts at 0 again after every pause.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct UploadMeter {
    base: u64,
    last: u64,
}

impl UploadMeter {
    pub fn new(base: u64) -> Self {
        UploadMeter { base, last: 0 }
    }

    pub fn update(&mut self, counter: u64) -> u64 {
        if counter < self.last {
            self.base += self.last;
        }
        self.last = counter;
        self.base + self.last
    }
}

#[derive(Default)]
struct Driver {
    engine: Option<(Engine, StartedWith)>,
    loaded: HashMap<String, Loaded>,
    /// Magnets waiting for peers to send the metadata.
    resolving: HashMap<String, JoinHandle<()>>,
    idle_since: Option<Instant>,
    /// After a failed start.
    retry_at: Option<(Instant, StartedWith)>,
    sent: Vec<ClientTorrent>,
}

fn active(t: &BuiltinTorrent) -> bool {
    !t.paused && t.error.is_none()
}

impl Builtin {
    /// Runs the engine until [`Self::close`]. Must run on the tokio runtime.
    pub async fn run(&self) {
        self.shared.running.send_replace(true);
        // Also when this task is dropped, so `close` never waits for nothing.
        struct Stopped<'a>(&'a Builtin);
        impl Drop for Stopped<'_> {
            fn drop(&mut self) {
                self.0.shared.running.send_replace(false);
            }
        }
        let _stopped = Stopped(self);

        let rows = self.shared.db.builtin_torrents().unwrap_or_default();
        // An unplugged drive or a full disk may be fine by now.
        for t in rows.iter().filter(|t| t.error.is_some() && !t.paused) {
            let _ = (self.shared.db).edit_builtin_torrent(&t.hash, |t| t.error = None);
        }
        if rows.iter().any(|t| !t.paused) {
            tokio::select! {
                _ = self.shared.wake.notified() => {}
                _ = tokio::time::sleep(START_DELAY) => {}
            }
        }
        let mut driver = Driver::default();
        while !self.closed() {
            match driver.pass(self).await {
                Some(next) => tokio::select! {
                    _ = self.shared.wake.notified() => {}
                    _ = tokio::time::sleep(next) => {}
                },
                None => self.shared.wake.notified().await,
            }
        }
        driver.quit(self).await;
    }

    fn closed(&self) -> bool {
        self.shared.closed.load(Ordering::Acquire)
    }

    fn emit(&self, e: TorrentEvent) {
        let _ = self.shared.events.try_send(e);
    }

    /// The torrent cannot go on; resuming it or the next start tries again.
    fn fail(&self, t: &BuiltinTorrent, error: &str) {
        let _ = self.edit(&t.hash, |t| t.error = Some(error.to_string()));
        let message = format!("{}: {error}", t.name);
        self.emit(TorrentEvent::Notify(notify::download_error(&message)));
    }

    /// The torrent is not something to download. Unlike after [`Self::fail`], the next start
    /// does not try again.
    fn refuse(&self, t: &BuiltinTorrent, error: &str) {
        let _ = self.edit(&t.hash, |t| t.paused = true);
        self.fail(t, error);
    }

    /// The engine's own files of a torrent it does not have loaded.
    fn delete_engine_files(&self, hash: &str) {
        let resume_data = self.shared.state_dir.join(format!("{hash}.bitv"));
        let _ = std::fs::remove_file(resume_data);
        let _ = std::fs::remove_dir_all(self.parts_dir(hash));
    }

    /// The episode the torrent was downloaded for is watched.
    fn watched(&self, hash: &str) -> bool {
        let db = &self.shared.db;
        let Some(job) = db.download_by_hash(hash).ok().flatten() else {
            return false;
        };
        let (Some(id), Some((_, last))) = (job.media_id, job.episode) else {
            return false;
        };
        let entry = db.store().get_entry(id).ok().flatten();
        entry.is_some_and(|e| e.progress >= last)
    }

    /// Ask peers for a magnet's `.torrent` until they send it.
    async fn resolve(self, session: Arc<Session>, hash: String, magnet: String) {
        loop {
            let options = AddTorrentOptions {
                list_only: true,
                initial_peers: self.shared.local_peers.clone(),
                ..Default::default()
            };
            let added = session.add_torrent(AddTorrent::from_url(&magnet), Some(options));
            match added.await {
                Ok(AddTorrentResponse::ListOnly(found)) => {
                    return self.resolved(&hash, &found.torrent_bytes);
                }
                Ok(_) => return,
                Err(e) => tracing::debug!("no metadata for {hash}: {e:#}"),
            }
            tokio::time::sleep(RETRY).await;
        }
    }

    fn resolved(&self, hash: &str, torrent: &[u8]) {
        let db = &self.shared.db;
        match TorrentFiles::read_new(torrent) {
            Ok(files) => {
                // The bytes last: with them the torrent counts as known.
                let saved = db
                    .edit_builtin_torrent(hash, |t| files.describe(t))
                    .and_then(|_| db.set_builtin_torrent_file(hash, torrent));
                if let Err(e) = saved {
                    self.emit(TorrentEvent::Error(e.to_string()));
                }
            }
            Err(e) => {
                if let Ok(Some(t)) = db.builtin_torrent(hash) {
                    self.refuse(&t, &e.to_string());
                }
            }
        }
        self.shared.wake.notify_one();
    }
}

impl Driver {
    /// One look at everything. Returns when to look again without being woken.
    async fn pass(&mut self, b: &Builtin) -> Option<Duration> {
        let rows = match b.shared.db.builtin_torrents() {
            Ok(rows) => rows,
            Err(e) => {
                tracing::warn!("built-in client: {e}");
                return Some(SLOW);
            }
        };
        let by_hash: HashMap<&str, &BuiltinTorrent> =
            rows.iter().map(|t| (t.hash.as_str(), t)).collect();
        self.resolving.retain(|hash, task| {
            let keep = by_hash
                .get(hash.as_str())
                .is_some_and(|t| active(t) && !t.has_metadata)
                && !task.is_finished();
            if !keep {
                task.abort();
            }
            keep
        });
        self.finish_removals(b).await;
        let gone: Vec<String> = self
            .loaded
            .keys()
            .filter(|h| !by_hash.contains_key(h.as_str()))
            .cloned()
            .collect();
        for hash in gone {
            self.unload(b, &hash).await;
        }

        let settings = lock(&b.shared.settings).clone();
        if rows.iter().any(active) {
            self.idle_since = None;
            if !self.start_engine(b, &settings).await {
                self.send(b);
                return Some(RETRY);
            }
        } else {
            lock(&b.shared.engine_error).take();
        }
        let mut next = None;
        if let Some((engine, _)) = &self.engine {
            let limit = |kib: u32| NonZeroU32::new(kib.saturating_mul(1024));
            let limits = &engine.session.ratelimits;
            limits.set_download_bps(limit(settings.down_limit_kib));
            limits.set_upload_bps(limit(settings.up_limit_kib));
            let session = engine.session.clone();
            for t in &rows {
                let look = self.follow(b, &session, &settings, t).await;
                next = [next, look].into_iter().flatten().min();
            }
            if next.is_none() {
                let since = *self.idle_since.get_or_insert_with(Instant::now);
                let left = IDLE.saturating_sub(since.elapsed());
                if left.is_zero() {
                    self.stop_engine(b).await;
                } else {
                    next = Some(left);
                }
            }
        }
        self.send(b);
        next
    }

    /// Bring one torrent to what its row says.
    async fn follow(
        &mut self,
        b: &Builtin,
        session: &Arc<Session>,
        settings: &BuiltinSettings,
        t: &BuiltinTorrent,
    ) -> Option<Duration> {
        if !self.loaded.contains_key(&t.hash) {
            if !active(t) {
                return None;
            }
            if !t.has_metadata {
                if let Some(magnet) = &t.magnet {
                    self.resolving.entry(t.hash.clone()).or_insert_with(|| {
                        let (b, hash) = (b.clone(), t.hash.clone());
                        tokio::spawn(b.resolve(session.clone(), hash, magnet.clone()))
                    });
                }
                return Some(SLOW);
            }
            return match self.load(b, session, t).await {
                Ok(true) => Some(FAST),
                Ok(false) => None,
                Err(e) => {
                    b.fail(t, &e.to_string());
                    None
                }
            };
        }
        let l = self.loaded.get_mut(&t.hash)?;
        let stats = l.handle.stats();
        match stats.state {
            TorrentStatsState::Error => {
                let error = stats.error.unwrap_or_default();
                self.unload(b, &t.hash).await;
                // Errors come with their causes, one per line.
                b.fail(t, error.lines().next().unwrap_or("Unknown error."));
                return None;
            }
            TorrentStatsState::Initializing { paused } => {
                if !active(t) && !paused {
                    log(session.pause(&l.handle).await);
                }
                return Some(FAST);
            }
            TorrentStatsState::Live | TorrentStatsState::Paused => {}
        }

        let wanted: HashSet<usize> = l.files.wanted_indices(&t.unwanted).collect();
        let current = l.handle.only_files();
        if current.is_none_or(|c| c.into_iter().collect::<HashSet<_>>() != wanted) {
            // A live torrent keeps the files it opened, so it is changed while paused.
            if !l.handle.is_paused() {
                log(session.pause(&l.handle).await);
            }
            log(session.update_only_files(&l.handle, &wanted).await);
        }
        if active(t) == l.handle.is_paused() {
            log(if active(t) {
                session.unpause(&l.handle).await
            } else {
                session.pause(&l.handle).await
            });
        }
        let stats = l.handle.stats();
        let fake = match l.fake.get() {
            Some(index) => Ok(Some(*index)),
            None if t.done_at.is_none() => l.files.fake(t, &stats.file_progress),
            None => Ok(None),
        };
        match fake {
            Ok(None) => {}
            Ok(Some(index)) => {
                self.refuse_fake(b, t, index).await;
                return None;
            }
            Err(e) => {
                self.unload(b, &t.hash).await;
                b.fail(t, &e.to_string());
                return None;
            }
        }
        let t = self.progress(b, t, &stats);
        if !active(&t) {
            return None;
        }
        if t.done_at.is_none() {
            return Some(FAST);
        }
        if stop_seeding(settings, t.uploaded, t.size, b.watched(&t.hash)) {
            self.stop_seeding(b, &t).await;
            return None;
        }
        Some(SLOW)
    }

    /// `false`: there is nothing left of it to download or seed.
    async fn load(
        &mut self,
        b: &Builtin,
        session: &Arc<Session>,
        t: &BuiltinTorrent,
    ) -> ClientResult<bool> {
        let other = |e: String| crate::clients::ClientError::Other(e);
        let db = &b.shared.db;
        let Some(bytes) = db
            .builtin_torrent_file(&t.hash)
            .map_err(super::store_error)?
        else {
            return Ok(false);
        };
        let files = TorrentFiles::read(&bytes)?;
        // An unmounted drive must not get a new folder in its place.
        if !t.folder.is_dir() {
            return Err(other(format!("Folder not found: {}", t.folder.display())));
        }
        // Never download again what the user moved or deleted.
        let missing = files.missing(t);
        let mut unwanted = t.unwanted.clone();
        unwanted.extend(&missing);
        if !missing.is_empty() {
            let left = t.done_at.is_none() && files.wanted(&unwanted).next().is_some();
            b.edit(&t.hash, |t| {
                if left {
                    files.select(t, unwanted.clone());
                } else {
                    t.paused = true;
                    t.error = Some("The files were moved or deleted.".into());
                }
            })?;
            if !left {
                return Ok(false);
            }
        }
        let fake = Arc::<OnceLock<usize>>::default();
        let storage = VideoStorage {
            parts: b.parts_dir(&t.hash),
            videos: Arc::new(files.videos()),
            fake: fake.clone(),
        };
        let options = AddTorrentOptions {
            only_files: Some(files.wanted_indices(&unwanted).collect()),
            output_folder: Some(t.output.to_string_lossy().into_owned()),
            // Needed to go on with files that are already there.
            overwrite: true,
            storage_factory: Some(storage.boxed()),
            initial_peers: b.shared.local_peers.clone(),
            ..Default::default()
        };
        let handle = session
            .add_torrent(AddTorrent::from_bytes(bytes), Some(options))
            .await
            .map_err(|e| other(format!("{e:#}")))?
            .into_handle()
            .ok_or_else(|| other("The engine did not take the torrent.".into()))?;
        lock(&b.shared.live).insert(t.hash.clone(), handle.clone());
        self.loaded.insert(
            t.hash.clone(),
            Loaded {
                handle,
                files,
                fake,
                upload: UploadMeter::new(t.uploaded),
                saved_at: Instant::now(),
            },
        );
        Ok(true)
    }

    /// Save what the engine has of a torrent and say when files or all of it are complete.
    fn progress(
        &mut self,
        b: &Builtin,
        t: &BuiltinTorrent,
        stats: &TorrentStats,
    ) -> BuiltinTorrent {
        let mut now = t.clone();
        let Some(l) = self.loaded.get_mut(&t.hash) else {
            return now;
        };
        now.uploaded = l.upload.update(stats.uploaded_bytes);
        now.have = files::have(t, &stats.file_progress).unwrap_or(t.have);
        if t.done_at.is_none() {
            now.unfinished = l.files.unfinished(t, &stats.file_progress);
            if stats.finished {
                now.done_at = Some(b.shared.clock.now());
            }
        }
        let files_changed = now.unfinished != t.unfinished || now.done_at != t.done_at;
        let numbers_due =
            (now.have, now.uploaded) != (t.have, t.uploaded) && l.saved_at.elapsed() >= SAVE_EVERY;
        if !files_changed && !numbers_due {
            return now;
        }
        l.saved_at = Instant::now();
        let saved = b.shared.db.edit_builtin_torrent(&t.hash, |row| {
            (row.have, row.uploaded) = (now.have, now.uploaded);
            // Not when the selection changed in the meantime: the next look does it.
            if row.unwanted == t.unwanted {
                row.unfinished = now.unfinished.clone();
                row.done_at = now.done_at;
            }
        });
        match saved {
            Ok(Some(row)) => now = row,
            Ok(None) => return now,
            Err(e) => {
                b.emit(TorrentEvent::Error(e.to_string()));
                return now;
            }
        }
        if now.unfinished.len() < t.unfinished.len() {
            b.emit(TorrentEvent::FilesCompleted);
        }
        if now.done_at.is_some() && t.done_at.is_none() {
            b.emit(TorrentEvent::Notify(notify::download_done(&now.name)));
            b.finish_downloads();
        }
        now
    }

    /// Something else under a video's name: nothing in this torrent can be trusted.
    async fn refuse_fake(&mut self, b: &Builtin, t: &BuiltinTorrent, index: usize) {
        let files = self.loaded.get(&t.hash).map(|l| l.files.clone());
        self.unload(b, &t.hash).await;
        let name = files.map_or_else(String::new, |f| f.delete_fake(t, index));
        b.delete_engine_files(&t.hash);
        b.refuse(t, &format!("Not a video file: {name}"));
    }

    /// Seeded enough: the torrent stays in the list, stopped.
    async fn stop_seeding(&mut self, b: &Builtin, t: &BuiltinTorrent) {
        let files = self.loaded.get(&t.hash).map(|l| l.files.clone());
        self.unload(b, &t.hash).await;
        if let Some(files) = files {
            files.delete_leftovers(t);
        }
        let _ = std::fs::remove_dir_all(b.parts_dir(&t.hash));
        let _ = b.edit(&t.hash, |row| {
            row.paused = true;
            // Resumed by the user, it seeds as much again.
            row.uploaded = 0;
            row.unfinished.clear();
        });
    }

    async fn finish_removals(&mut self, b: &Builtin) {
        loop {
            // Kept in the list until it is done, see `Builtin::removal_done`.
            let Some(removal) = lock(&b.shared.removals).first().cloned() else {
                return;
            };
            let Removal {
                mut torrent,
                files,
                delete_files,
            } = removal;
            if let Some(l) = self.loaded.get(&torrent.hash) {
                // A file completed since the last look is kept.
                let progress = l.handle.stats().file_progress;
                if !progress.is_empty() {
                    torrent.unfinished = l.files.unfinished(&torrent, &progress);
                }
            }
            self.unload(b, &torrent.hash).await;
            if let Some(files) = files {
                files.delete(&torrent, delete_files);
            }
            b.delete_engine_files(&torrent.hash);
            lock(&b.shared.removals).remove(0);
        }
    }

    /// Take a torrent out of the engine. The files stay.
    async fn unload(&mut self, b: &Builtin, hash: &str) {
        let Some(l) = self.loaded.remove(hash) else {
            return;
        };
        lock(&b.shared.live).remove(hash);
        if let Some((engine, _)) = &self.engine {
            let id = TorrentIdOrHash::Id(l.handle.id());
            log(engine.session.delete(id, false).await);
        }
    }

    /// Whether the engine runs, with the current settings.
    async fn start_engine(&mut self, b: &Builtin, settings: &BuiltinSettings) -> bool {
        let with = StartedWith::new(settings);
        if self.engine.as_ref().is_some_and(|(_, w)| *w == with) {
            return true;
        }
        if let Some((at, w)) = &self.retry_at
            && *w == with
            && Instant::now() < *at
        {
            return false;
        }
        self.stop_engine(b).await;
        let state_dir = b.shared.state_dir.clone();
        // librqbit would load its own list from here; ours is in the database.
        let _ = std::fs::remove_file(state_dir.join("session.json"));
        let saved = b.shared.db.builtin_port();
        let config = EngineConfig {
            state_dir,
            listen_ports: match with.port {
                0 => saved.into_iter().chain([0]).collect(),
                port => vec![port],
            },
            upnp: with.upnp,
            max_peers: with.max_peers as usize,
            local_only: b.shared.local_peers.is_some(),
        };
        match Engine::start(&config).await {
            Ok(engine) => {
                self.retry_at = None;
                lock(&b.shared.engine_error).take();
                if let Some(port) = engine.listen_port()
                    && with.port == 0
                    && saved != Some(port)
                {
                    let _ = b.shared.db.set_builtin_port(port);
                }
                self.engine = Some((engine, with));
                true
            }
            Err(e) => {
                let e = e.to_string();
                tracing::warn!("the built-in torrent client did not start: {e}");
                self.retry_at = Some((Instant::now() + RETRY, with));
                let before = lock(&b.shared.engine_error).replace(e.clone());
                if before.as_ref() != Some(&e) {
                    b.emit(TorrentEvent::Notify(notify::download_error(&e)));
                }
                false
            }
        }
    }

    /// Let go of every torrent, with its numbers saved, and hand out the engine to stop.
    fn detach(&mut self, b: &Builtin) -> Option<Engine> {
        self.idle_since = None;
        self.resolving.drain().for_each(|(_, task)| task.abort());
        lock(&b.shared.live).clear();
        for (hash, mut l) in self.loaded.drain() {
            let stats = l.handle.stats();
            let uploaded = l.upload.update(stats.uploaded_bytes);
            let _ = b.shared.db.edit_builtin_torrent(&hash, |t| {
                t.have = files::have(t, &stats.file_progress).unwrap_or(t.have);
                t.uploaded = uploaded;
            });
        }
        self.engine.take().map(|(engine, _)| engine)
    }

    async fn stop_engine(&mut self, b: &Builtin) {
        if let Some(engine) = self.detach(b) {
            engine.stop().await;
        }
    }

    async fn quit(&mut self, b: &Builtin) {
        if let Some(engine) = self.detach(b) {
            let _ = tokio::time::timeout(QUIT_STOP, engine.stop()).await;
            tokio::time::sleep(QUIT_FLUSH).await;
        }
    }

    /// Push the list to the app when it changed.
    fn send(&mut self, b: &Builtin) {
        if let Ok(list) = b.torrents()
            && list != self.sent
        {
            self.sent = list.clone();
            b.emit(TorrentEvent::Transfers(list));
        }
    }
}

fn log<E: std::fmt::Display>(r: Result<(), E>) {
    if let Err(e) = r {
        tracing::warn!("built-in client: {e:#}");
    }
}
