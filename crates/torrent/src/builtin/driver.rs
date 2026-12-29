//! The task that owns the engine and makes it follow the `builtin_torrent` rows.

use super::engine::Cut;
use super::files::{self, TorrentFiles};
use super::proxy::{self, NO_HTTP_TRACKER, Route};
use super::storage::VideoStorage;
use super::{
    Builtin, Engine, EngineConfig, PRELOAD_KEEP_SECS, Removal, lock, none_chosen, stop_seeding,
};
use crate::clients::{ClientError, ClientResult, ClientTorrent};
use crate::lookup::{analyzer_media, watched_at};
use crate::model::MediaId;
use crate::notify;
use crate::repo::BuiltinTorrent;
use crate::service::TorrentEvent;
use crate::settings::BuiltinSettings;
use librqbit::api::TorrentIdOrHash;
use librqbit::storage::StorageFactoryExt;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ManagedTorrent, ManagedTorrentState,
    Session, TorrentStats, TorrentStatsState,
};
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::path::PathBuf;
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
/// How long at most until preloads are looked at again.
const PRELOAD_LOOK_SECS: i64 = 3600;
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
}

impl StartedWith {
    fn new(s: &BuiltinSettings) -> Self {
        StartedWith {
            port: s.listen_port,
            upnp: s.upnp,
        }
    }
}

const DISK_FULL: &str = "The disk is full.";

struct Loaded {
    handle: Arc<ManagedTorrent>,
    files: TorrentFiles,
    /// See [`VideoStorage::fake`].
    fake: Arc<OnceLock<usize>>,
    /// The selection it was loaded with. Another one means loading it again: a file nobody
    /// wants is kept in another place.
    unwanted: Vec<u32>,
    upload: UploadMeter,
    saved_at: Instant,
    /// The anime, progress and unwanted files [`Builtin::watched`] last said no to: the file names
    /// are only read again when one of them changes.
    not_watched: Option<(MediaId, u32, Vec<u32>)>,
}

impl Loaded {
    /// The engine's numbers for `t`, see [`TorrentFiles::settle`].
    fn stats(&self, t: &BuiltinTorrent) -> TorrentStats {
        let mut stats = self.handle.stats();
        self.files.settle(t, &self.unwanted, &mut stats);
        stats
    }

    fn save_numbers(&mut self, b: &Builtin, hash: &str) {
        // See `Builtin::check_again`: they say nothing about the row any more.
        if !b.resume_data(hash).exists() {
            return;
        }
        let stats = self.handle.stats();
        let uploaded = self.upload.update(stats.uploaded_bytes);
        let _ = b.shared.db.edit_builtin_torrent(hash, |t| {
            t.have = files::have(t, &stats.file_progress).unwrap_or(t.have);
            t.uploaded = uploaded;
        });
    }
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
    /// What the engine was started for; it never outlives a change of this.
    route: Option<Route>,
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
    // Its files are known, but not yet which of them to download.
    let undecided = t.has_metadata && none_chosen(t);
    !t.paused && t.error.is_none() && !undecided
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

    /// Why the engine does not run although a torrent needs it, or that it does again. `true`:
    /// that is news.
    fn set_engine_error(&self, error: Option<String>) -> bool {
        let mut now = lock(&self.shared.engine_error);
        let news = *now != error;
        *now = error;
        drop(now);
        if news {
            self.emit(TorrentEvent::ClientWaitChanged);
        }
        news
    }

    /// The torrent cannot go on; resuming it or the next start tries again.
    fn fail(&self, t: &BuiltinTorrent, error: &str) {
        if matches!(self.row(&t.hash), Ok(Some(t)) if t.preload.is_some()) {
            // Nobody asked for it.
            tracing::debug!("preload of {}: {error}", t.name);
            let _ = self.remove_torrent(&t.hash, false);
            return;
        }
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

    pub(super) fn resume_data(&self, hash: &str) -> PathBuf {
        self.shared.state_dir.join(format!("{hash}.bitv"))
    }

    /// Delete the resume data when a video does not go where it went the last time: the engine
    /// believes it without reading the files. A video nobody wanted left a file in `parts`.
    pub(super) fn check_again_if_moved(
        &self,
        hash: &str,
        files: &TorrentFiles,
        unwanted: &[u32],
    ) -> std::io::Result<()> {
        let parts = self.parts_dir(hash);
        let moved: Vec<PathBuf> = files
            .videos()
            .into_keys()
            .map(|i| (parts.join(i.to_string()), unwanted.contains(&(i as u32))))
            .filter(|(part, unwanted)| part.exists() != *unwanted)
            .map(|(part, _)| part)
            .collect();
        if moved.is_empty() {
            return Ok(());
        }
        match std::fs::remove_file(self.resume_data(hash)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        for part in moved {
            let _ = std::fs::remove_file(part);
        }
        Ok(())
    }

    /// Remove the preloads nobody played in time (#415), and say when the next one goes.
    fn expire_preloads(&self) -> Option<Duration> {
        let rows = self.shared.db.builtin_torrents().unwrap_or_default();
        let now = self.shared.clock.now();
        let mut next = None;
        for t in rows.iter().filter(|t| t.preload.is_some()) {
            let left = t.added_at + PRELOAD_KEEP_SECS - now;
            if left > 0 {
                next = next.into_iter().chain([left]).min();
            } else if t.folder.is_dir() {
                let _ = self.remove_torrent(&t.hash, false);
            } else {
                // Its half file is on a drive that is not connected.
                next = next.into_iter().chain([PRELOAD_LOOK_SECS]).min();
            }
        }
        // Not longer: the timer does not run while the computer sleeps.
        next.map(|s| Duration::from_secs(s.min(PRELOAD_LOOK_SECS) as u64))
    }

    /// The engine's own files of a torrent it does not have loaded.
    fn delete_engine_files(&self, hash: &str) {
        let _ = std::fs::remove_file(self.resume_data(hash));
        let _ = std::fs::remove_dir_all(self.parts_dir(hash));
    }

    /// Every wanted episode is watched. A rewatch starts at progress 0 again, so it counts anew.
    fn watched(&self, l: &mut Loaded, t: &BuiltinTorrent) -> bool {
        let store = self.shared.db.store();
        let Some(id) = t.media_id else {
            return false;
        };
        let Some(entry) = store.get_entry(id).ok().flatten() else {
            return false;
        };
        let now = (id, entry.progress, t.unwanted.clone());
        if l.not_watched.as_ref() == Some(&now) {
            return false;
        }
        let mut files = l.files.client_files();
        files.retain(|f| !t.unwanted.contains(&f.index));
        let (media, data) = analyzer_media(store, Some(id));
        let watched = watched_at(&files, &media, &data).is_some_and(|at| entry.progress >= at);
        l.not_watched = (!watched).then_some(now);
        watched
    }

    /// Ask peers for a magnet's `.torrent` until they send it. `magnet` is what the engine gets,
    /// which leaves out trackers of the `original` with a proxy.
    async fn resolve(
        self,
        session: Arc<Session>,
        hash: String,
        magnet: String,
        original: Option<String>,
    ) {
        let found = async {
            loop {
                let options = AddTorrentOptions {
                    list_only: true,
                    initial_peers: self.shared.local_peers.clone(),
                    ..Default::default()
                };
                let added = session.add_torrent(AddTorrent::from_url(&magnet), Some(options));
                match added.await {
                    Ok(AddTorrentResponse::ListOnly(found)) => return Some(found.torrent_bytes),
                    Ok(_) => return None,
                    Err(e) => tracing::debug!("no metadata for {hash}: {e:#}"),
                }
                tokio::time::sleep(RETRY).await;
            }
        };
        // Asking for metadata does not end with the session by itself.
        let found = tokio::select! {
            biased;
            _ = session.cancellation_token().cancelled() => None,
            found = found => found,
        };
        if let Some(torrent) = found {
            let whole = original.and_then(|m| proxy::with_trackers_of(&m, &torrent));
            self.resolved(&hash, whole.as_deref().unwrap_or(&torrent));
        }
    }

    fn resolved(&self, hash: &str, torrent: &[u8]) {
        let db = &self.shared.db;
        let files = TorrentFiles::read_new(torrent).and_then(|files| {
            // The engine would load another torrent than the row's.
            if files.hash == hash {
                Ok(files)
            } else {
                Err(ClientError::Rejected("Invalid magnet link.".into()))
            }
        });
        match files {
            // As in `Builtin::change`.
            Ok(files) => {
                while let Ok(Some(before)) = db.builtin_torrent(hash) {
                    let mut after = before.clone();
                    files.describe(&mut after);
                    match db.set_builtin_torrent_file(torrent, &before, &after) {
                        Ok(true) => break,
                        Ok(false) => {}
                        Err(e) => {
                            self.emit(TorrentEvent::Error(e.to_string()));
                            break;
                        }
                    }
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
    fn proxied(&self) -> bool {
        matches!(self.route, Some(Route::Socks5(_)))
    }

    /// Another proxy, or none any more: stop the engine, which [`Builtin::set_proxy`] cut off
    /// already.
    async fn follow_route(&mut self, b: &Builtin) {
        let route = lock(&b.shared.network).route.clone();
        // Also when it changed back in the meantime: the engine is cut off all the same.
        let cut = (self.engine.as_ref())
            .is_some_and(|(e, _)| e.session.cancellation_token().is_cancelled());
        if self.route == route && !cut {
            return;
        }
        self.stop_engine(b).await;
        self.route = route;
        self.retry_at = None;
        let rows = b.shared.db.builtin_torrents().unwrap_or_default();
        for t in (rows.iter()).filter(|t| t.error.as_deref() == Some(NO_HTTP_TRACKER)) {
            let _ = (b.shared.db).edit_builtin_torrent(&t.hash, |t| t.error = None);
        }
    }

    /// One look at everything. Returns when to look again without being woken.
    async fn pass(&mut self, b: &Builtin) -> Option<Duration> {
        self.follow_route(b).await;
        let expiry = b.expire_preloads();
        // Before the rows are read: a torrent that is added again waits for this.
        self.finish_removals(b).await;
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

        let settings = lock(&b.shared.settings).clone();
        if rows.iter().any(active) {
            self.idle_since = None;
            if !self.start_engine(b, &settings).await {
                self.send(b);
                return Some(RETRY);
            }
        } else {
            b.set_engine_error(None);
        }
        let mut next = None;
        if let Some((engine, _)) = &self.engine {
            let limit = |kib: u32| NonZeroU32::new(kib.saturating_mul(1024));
            let limits = &engine.session.ratelimits;
            // Only a new value: every set starts over with a full second's worth to spend.
            let (down, up) = (limit(settings.down_limit_kib), limit(settings.up_limit_kib));
            if limits.get_download_bps() != down {
                limits.set_download_bps(down);
            }
            if limits.get_upload_bps() != up {
                limits.set_upload_bps(up);
            }
            let session = engine.session.clone();
            for t in &rows {
                // The proxy changed: the next look, which comes at once, stops the engine.
                if session.cancellation_token().is_cancelled() {
                    break;
                }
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
        [next, expiry].into_iter().flatten().min()
    }

    /// Bring one torrent to what its row says.
    async fn follow(
        &mut self,
        b: &Builtin,
        session: &Arc<Session>,
        settings: &BuiltinSettings,
        t: &BuiltinTorrent,
    ) -> Option<Duration> {
        if active(t) && t.done_at.is_none() && b.out_of_room(&t.folder) {
            b.fail(t, DISK_FULL);
            // The next look pauses it.
            return Some(Duration::ZERO);
        }
        if !self.loaded.contains_key(&t.hash) {
            if !active(t) {
                return None;
            }
            if !t.has_metadata {
                if let Some(magnet) = &t.magnet
                    && !self.resolving.contains_key(&t.hash)
                {
                    let (magnet, original) = if self.proxied() {
                        let Some(left) = proxy::magnet_for_proxy(&t.hash, magnet) else {
                            b.fail(t, NO_HTTP_TRACKER);
                            return None;
                        };
                        (left, Some(magnet.clone()))
                    } else {
                        (magnet.clone(), None)
                    };
                    let resolve =
                        (b.clone()).resolve(session.clone(), t.hash.clone(), magnet, original);
                    (self.resolving).insert(t.hash.clone(), tokio::spawn(resolve));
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
        let moved = l.unwanted != t.unwanted;
        let stats = l.handle.stats();
        match stats.state {
            TorrentStatsState::Error => {
                let error = l.handle.with_state(|s| match s {
                    ManagedTorrentState::Error(e) => Some(engine_error(e)),
                    _ => None,
                });
                self.unload(b, &t.hash).await;
                b.fail(t, error.as_deref().unwrap_or("Unknown error."));
                return None;
            }
            TorrentStatsState::Initializing { paused } => {
                if paused && check_stopped(&l.handle) {
                    // It would start from the beginning anyway, so it is loaded again when it
                    // is resumed, with the files that are selected by then.
                    self.unload(b, &t.hash).await;
                    return active(t).then_some(Duration::ZERO);
                }
                // The end of the check already gives the wanted files their length.
                if (!active(t) || moved) && !paused {
                    log(session.pause(&l.handle).await);
                }
                return Some(FAST);
            }
            TorrentStatsState::Live | TorrentStatsState::Paused => {}
        }

        if moved || !b.resume_data(&t.hash).exists() {
            // Or a file that is gone is asked for again, see `Builtin::check_again`.
            self.unload(b, &t.hash).await;
            return active(t).then_some(Duration::ZERO);
        }
        // Not `is_paused`: a torrent paused during the check of its resume data runs after it.
        match stats.state {
            TorrentStatsState::Paused if active(t) => log(session.unpause(&l.handle).await),
            TorrentStatsState::Live if !active(t) => log(session.pause(&l.handle).await),
            _ => {}
        }
        let stats = l.stats(t);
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
        if t.preload.is_some() && t.half_done() {
            let _ = b.edit(&t.hash, |row| {
                if row.preload.is_some() {
                    (row.paused, row.have) = (true, t.have);
                }
            });
            return Some(Duration::ZERO);
        }
        if t.done_at.is_none() {
            return Some(FAST);
        }
        let watched = settings.seed_until_watched
            && (self.loaded.get_mut(&t.hash)).is_some_and(|l| b.watched(l, &t));
        if stop_seeding(settings, t.uploaded, t.size, watched) {
            self.stop_seeding(b, &t).await;
            return None;
        }
        Some(SLOW)
    }

    /// `false`: not with this row.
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
        if !missing.is_empty() {
            let mut unwanted = t.unwanted.clone();
            unwanted.extend(&missing);
            let left = t.done_at.is_none() && files.wanted(&unwanted).next().is_some();
            b.edit(&t.hash, |row| {
                if (&row.unwanted, &row.unfinished, row.done_at)
                    != (&t.unwanted, &t.unfinished, t.done_at)
                {
                    // Asked for again in the meantime.
                } else if left {
                    files.select(row, unwanted);
                } else {
                    row.paused = true;
                    row.error = Some("The files were moved or deleted.".into());
                }
            })?;
            // The edit makes the next look come at once.
            return Ok(false);
        }
        let (bytes, trackers) = if self.proxied() {
            let (bytes, trackers) = proxy::torrent_for_proxy(&bytes)?;
            if trackers.is_empty() {
                if t.done_at.is_none() {
                    return Err(other(NO_HTTP_TRACKER.into()));
                }
                // It only cannot seed: nothing to notify about.
                b.edit(&t.hash, |row| row.error = Some(NO_HTTP_TRACKER.into()))?;
                return Ok(false);
            }
            (bytes, Some(trackers))
        } else {
            (bytes.to_vec(), None)
        };
        b.check_again_if_moved(&t.hash, &files, &t.unwanted)
            .map_err(|e| other(e.to_string()))?;
        let mut videos = files.videos();
        videos.retain(|i, _| !t.unwanted.contains(&(*i as u32)));
        let fake = Arc::<OnceLock<usize>>::default();
        let storage = VideoStorage {
            parts: b.parts_dir(&t.hash),
            videos: Arc::new(videos),
            fake: fake.clone(),
        };
        let options = AddTorrentOptions {
            only_files: Some(files.wanted_indices(&t.unwanted).collect()),
            output_folder: Some(t.output.to_string_lossy().into_owned()),
            // Needed to go on with files that are already there.
            overwrite: true,
            storage_factory: Some(storage.boxed()),
            initial_peers: b.shared.local_peers.clone(),
            trackers,
            ..Default::default()
        };
        let added = tokio::select! {
            biased;
            _ = session.cancellation_token().cancelled() => return Ok(false),
            added = session.add_torrent(AddTorrent::from_bytes(bytes), Some(options)) => added,
        };
        let handle = added
            .map_err(|e| other(engine_error(&e)))?
            .into_handle()
            .ok_or_else(|| other("The engine did not take the torrent.".into()))?;
        lock(&b.shared.live).insert(t.hash.clone(), handle.clone());
        self.loaded.insert(
            t.hash.clone(),
            Loaded {
                handle,
                files,
                fake,
                unwanted: t.unwanted.clone(),
                upload: UploadMeter::new(t.uploaded),
                saved_at: Instant::now(),
                not_watched: None,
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
        let Some(l) = self.loaded.get_mut(&t.hash) else {
            return t.clone();
        };
        let mut now = l.files.next_row(t, stats, b.shared.clock.now());
        now.uploaded = l.upload.update(stats.uploaded_bytes);
        if t.preload.is_some() {
            // Also a small one that is complete already: no episode until someone wants it.
            now.unfinished.clone_from(&t.unfinished);
            now.done_at = None;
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
            // Not when the selection changed in the meantime: the next look does it. Choosing a
            // deleted file again changes only the other two.
            if (&row.unwanted, &row.unfinished, row.done_at)
                == (&t.unwanted, &t.unfinished, t.done_at)
            {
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
            let files: Vec<std::path::PathBuf> = t
                .unfinished
                .iter()
                .filter(|p| !now.unfinished.contains(p))
                .map(std::path::PathBuf::from)
                .collect();
            b.emit(TorrentEvent::FilesCompleted(
                crate::service::CompletedFiles {
                    hash: now.hash.clone(),
                    media_id: now.media_id,
                    files,
                },
            ));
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
        self.unload(b, &t.hash).await;
        let _ = b.edit(&t.hash, |row| {
            // More was chosen in the meantime: the next look loads it again. The parts are
            // deleted in here, so nothing can be chosen between that and the check.
            if (&row.unwanted, &row.unfinished, row.done_at)
                != (&t.unwanted, &t.unfinished, t.done_at)
            {
                return;
            }
            let _ = std::fs::remove_dir_all(b.parts_dir(&t.hash));
            row.paused = true;
            // Resumed by the user, it seeds as much again.
            row.uploaded = 0;
            row.unfinished.clear();
        });
    }

    async fn finish_removals(&mut self, b: &Builtin) {
        loop {
            // Kept in the list until it is done, see `Builtin::removal_done`. Only this removes
            // from it.
            let Some(removal) = lock(&b.shared.removals).first().cloned() else {
                return;
            };
            let Removal {
                mut torrent,
                files,
                delete_files,
            } = removal;
            if let Some(l) = self.loaded.get(&torrent.hash)
                && torrent.preload.is_none()
            {
                // A file completed since the last look is kept.
                let progress = l.stats(&torrent).file_progress;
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
        let Some(mut l) = self.loaded.remove(hash) else {
            return;
        };
        l.save_numbers(b, hash);
        lock(&b.shared.live).remove(hash);
        if let Some((engine, _)) = &self.engine {
            let id = TorrentIdOrHash::Id(l.handle.id());
            log(engine.session.delete(id, false).await);
        }
    }

    /// Whether the engine runs, with the current settings.
    async fn start_engine(&mut self, b: &Builtin, settings: &BuiltinSettings) -> bool {
        let proxy = match &self.route {
            Some(Route::Direct) => None,
            Some(Route::Socks5(proxy)) => Some(proxy.clone()),
            Some(Route::Blocked(why)) => {
                if b.set_engine_error(Some((*why).into())) {
                    b.emit(TorrentEvent::Notify(notify::download_error(why)));
                }
                return false;
            }
            None => return false,
        };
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
        // librqbit would load its own list from here; ours is in the database. That list can have
        // UDP trackers, so with a proxy it has to be gone.
        let cleared = match std::fs::remove_file(state_dir.join("session.json")) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound && proxy.is_some() => {
                Err(ClientError::Other(e.to_string()))
            }
            _ => Ok(()),
        };
        let proxied = proxy.is_some();
        let saved = b.shared.db.builtin_port();
        let config = EngineConfig {
            state_dir,
            listen_ports: match with.port {
                0 => saved.into_iter().chain([0]).collect(),
                port => vec![port],
            },
            upnp: with.upnp,
            local_only: b.shared.local_peers.is_some(),
            proxy,
        };
        let ready = |cut: Cut| {
            let mut network = lock(&b.shared.network);
            if network.route == self.route {
                network.cut = Some(cut);
            } else {
                network.cut = None;
                cut();
            }
        };
        let started = match cleared {
            Ok(()) => {
                let started = Engine::start_with(&config, ready).await;
                if lock(&b.shared.network).cut.is_none() {
                    // The proxy changed. The next look, which comes at once, starts it anew.
                    if let Ok(engine) = started {
                        engine.stop().await;
                    }
                    return false;
                }
                started
            }
            Err(e) => Err(e),
        };
        match started {
            Ok(engine) => {
                self.retry_at = None;
                b.set_engine_error(None);
                if let Some(port) = engine.listen_port()
                    && !proxied
                    && with.port == 0
                    && saved != Some(port)
                {
                    let _ = b.shared.db.set_builtin_port(port);
                }
                *lock(&b.shared.session) = Some(engine.session.clone());
                self.engine = Some((engine, with));
                true
            }
            Err(e) => {
                let e = e.to_string();
                tracing::warn!("the built-in torrent client did not start: {e}");
                self.retry_at = Some((Instant::now() + RETRY, with));
                if b.set_engine_error(Some(e.clone())) {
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
        *lock(&b.shared.session) = None;
        for (hash, mut l) in self.loaded.drain() {
            l.save_numbers(b, &hash);
        }
        self.engine.take().map(|(engine, _)| engine)
    }

    async fn stop_engine(&mut self, b: &Builtin) {
        if let Some(engine) = self.detach(b) {
            engine.stop().await;
        }
    }

    async fn quit(&mut self, b: &Builtin) {
        // Nothing would know about their broken files the next time.
        self.finish_removals(b).await;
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

/// Whether the check of a torrent's files ended early because it was paused. Resuming it before
/// that can make librqbit take the end for an error. Only the running check shares its state.
fn check_stopped(handle: &ManagedTorrent) -> bool {
    handle.with_state(|s| match s {
        ManagedTorrentState::Initializing(check) => Arc::strong_count(check) == 1,
        _ => false,
    })
}

/// What to show for an error of the engine. What it was doing goes to the log.
fn engine_error(e: &anyhow::Error) -> String {
    tracing::warn!("built-in client: {e:#}");
    cause(e)
}

pub(super) fn cause(e: &anyhow::Error) -> String {
    let mut io = e.chain().filter_map(|c| c.downcast_ref::<std::io::Error>());
    if io.any(|e| e.kind() == std::io::ErrorKind::StorageFull) {
        return DISK_FULL.into();
    }
    e.root_cause().to_string()
}

fn log<E: std::fmt::Display>(r: Result<(), E>) {
    if let Err(e) = r {
        tracing::warn!("built-in client: {e:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::TorrentDb;
    use crate::service::SystemClock;
    use anyhow::Context;
    use seiton_store::Store;
    use seiton_store::settings::{ProxyKind, ProxySettings};
    use std::io::Error;

    /// A client whose task does not run.
    fn idle(dir: &std::path::Path) -> Builtin {
        let db = TorrentDb::open(Store::open_in_memory().unwrap()).unwrap();
        let (tx, _) = async_channel::unbounded();
        let settings = BuiltinSettings::default();
        Builtin::new(db, Arc::new(SystemClock), tx, dir.to_path_buf(), settings)
    }

    /// The app has not said yet whether there is a proxy, so going directly could be wrong.
    #[tokio::test]
    async fn no_engine_before_the_proxy_is_known() {
        let dir = tempfile::tempdir().unwrap();
        let b = idle(dir.path());
        let row = BuiltinTorrent {
            hash: "a".repeat(40),
            ..Default::default()
        };
        b.shared.db.add_builtin_torrent(&row, None).unwrap();
        let mut driver = Driver::default();
        driver.pass(&b).await;
        assert!(driver.engine.is_none());
        assert_eq!(b.engine_error(), None);
    }

    /// Not only at the driver's next look, which can be busy with a slow disk.
    #[tokio::test]
    async fn another_proxy_ends_the_traffic_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, _) = async_channel::unbounded();
        let b = Builtin::build(
            TorrentDb::open(Store::open_in_memory().unwrap()).unwrap(),
            Arc::new(SystemClock),
            tx,
            dir.path().to_path_buf(),
            BuiltinSettings::default(),
            Some(Vec::new()),
        );
        let row = BuiltinTorrent {
            hash: "a".repeat(40),
            ..Default::default()
        };
        b.shared.db.add_builtin_torrent(&row, None).unwrap();
        let direct = ProxySettings::default();
        let proxy = ProxySettings {
            kind: ProxyKind::Socks5,
            host: "proxy.invalid".into(),
            port: 1080,
            ..Default::default()
        };
        b.set_proxy(&direct);
        let mut driver = Driver::default();
        let session = |d: &Driver| d.engine.as_ref().unwrap().0.session.clone();
        driver.pass(&b).await;
        let first = session(&driver);
        b.set_proxy(&direct);
        assert!(!first.cancellation_token().is_cancelled(), "no change");
        b.set_proxy(&proxy);
        assert!(first.cancellation_token().is_cancelled());
        // Changed back before the driver saw it: the engine that was cut off is of no use.
        b.set_proxy(&direct);
        driver.pass(&b).await;
        assert!(!session(&driver).cancellation_token().is_cancelled());
        driver.stop_engine(&b).await;
    }

    /// More of a batch is chosen just when it has seeded enough.
    #[tokio::test]
    async fn a_choice_made_while_seeding_stops_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let b = idle(dir.path());
        let done = BuiltinTorrent {
            hash: "a".repeat(40),
            unwanted: vec![1],
            uploaded: 5,
            done_at: Some(1),
            ..Default::default()
        };
        let db = &b.shared.db;
        db.add_builtin_torrent(&done, None).unwrap();
        let row = || db.builtin_torrent(&done.hash).unwrap().unwrap();
        let looked_at = row();
        b.edit(&done.hash, |t| {
            t.unwanted.clear();
            t.unfinished = vec!["2.mkv".into()];
            t.done_at = None;
        })
        .unwrap();
        let chosen = row();
        let part = b.parts_dir(&done.hash).join("1");
        std::fs::create_dir_all(part.parent().unwrap()).unwrap();
        std::fs::write(&part, "x").unwrap();
        Driver::default().stop_seeding(&b, &looked_at).await;
        assert_eq!(row(), chosen);
        assert!(part.exists());

        // Nothing changed since this look.
        Driver::default().stop_seeding(&b, &chosen).await;
        assert!(row().paused && row().uploaded == 0 && !part.exists());
    }

    #[test]
    fn metadata_of_another_torrent_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let b = idle(dir.path());
        let pieces = "x".repeat(20);
        let torrent =
            format!("d4:infod6:lengthi1e4:name5:a.mkv12:piece lengthi16384e6:pieces20:{pieces}ee");
        let own = TorrentFiles::read(torrent.as_bytes()).unwrap().hash;
        for (hash, error) in [("a".repeat(40), Some("Invalid magnet link.")), (own, None)] {
            let t = BuiltinTorrent {
                hash: hash.clone(),
                ..Default::default()
            };
            b.shared.db.add_builtin_torrent(&t, None).unwrap();
            b.resolved(&hash, torrent.as_bytes());
            let t = b.row(&hash).unwrap().unwrap();
            assert_eq!(t.error.as_deref(), error);
            assert_eq!(t.paused, error.is_some());
            assert_eq!(t.has_metadata, error.is_none());
        }
    }

    #[test]
    fn an_engine_error_is_shown_as_its_cause() {
        let shown = |e: Error| cause(&Err::<(), _>(e).context("error writing").unwrap_err());
        let full: &[i32] = if cfg!(windows) { &[39, 112] } else { &[28] };
        for code in full {
            assert_eq!(shown(Error::from_raw_os_error(*code)), "The disk is full.");
        }
        let denied = || Error::from_raw_os_error(if cfg!(windows) { 5 } else { 13 });
        assert_eq!(shown(denied()), denied().to_string());
        assert_eq!(cause(&anyhow::anyhow!("no metadata")), "no metadata");
    }
}
