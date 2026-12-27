//! `TorrentService`: wires the pure modules to IO (sections 2.2, 6, 8.11, 14, 17, 19).
//!
//! Spawn [`TorrentService::run`] once on tokio; call the other methods from anywhere. Long
//! work (feed checks, automatic downloads, the download queue) happens on the run loop, one
//! job at a time; commands only update state and wake it. The UI listens to
//! [`TorrentEvent`]s and reads snapshots ([`TorrentService::feed`], `downloads()`, ...).

use crate::clients::{ClientCache, ClientTorrent};
use crate::examine::ReleaseIdentifier;
use crate::filter;
use crate::model::{ExaminedFeed, LibraryInfo, MediaId, TorrentItem};
use crate::net::{Http, Launcher};
use crate::notify::Notification;
use crate::repo::TorrentDb;
use crate::search::{SmartSearchOptions, TorrentPreview};
use crate::settings::{ClientKind, ClientSecrets, TorrentSettings};
use seiton_core::TitleLanguage;
use seiton_store::Store;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

mod automatic;
mod check;
mod clients;
mod downloads;
mod feed;
mod hints;
mod search;
mod sources;

// ---- clock --------------------------------------------------------------------------------

/// Wall clock in unix seconds (tests drive it with tokio's paused time).
pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> i64;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64)
    }
}

/// `base + elapsed` on tokio's clock.
#[derive(Clone, Copy, Debug)]
pub struct TokioClock {
    base: i64,
    start: tokio::time::Instant,
}

impl TokioClock {
    pub fn new(base: i64) -> Self {
        TokioClock {
            base,
            start: tokio::time::Instant::now(),
        }
    }
}

impl Clock for TokioClock {
    fn now(&self) -> i64 {
        self.base + self.start.elapsed().as_secs() as i64
    }
}

// ---- events -------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum TorrentEvent {
    /// The visible feed changed; read [`TorrentService::feed`].
    FeedChanged,
    /// A background latest check finished while a search list is shown (D-25).
    NewResultsAvailable,
    /// Status bar text (9.6 strings).
    Status(String),
    CheckStarted {
        host: String,
        manual: bool,
    },
    CheckFinished {
        ok: bool,
        message: String,
    },
    /// Show an OS notification (`seiton_platform::shell::notify`).
    Notify(Notification),
    /// Queue rows changed; read `downloads()`.
    DownloadsChanged,
    DownloadFinished {
        title: String,
        ok: bool,
        message: String,
        /// Anime to add to the list as Planning (the job's `add_to_list`, only when `ok`).
        add_to_list: Option<MediaId>,
    },
    FiltersChanged,
    ArchiveChanged,
    SettingsChanged,
    /// What downloads by itself changed (#438): read `shows()` and `needs_choice()`.
    AutomaticChanged,
    /// Downloads started or stopped waiting for the API client, or it is being started
    /// (#285); read `client_wait()`.
    ClientWaitChanged,
    /// The built-in client's torrents changed (#361): at most once a second, and only while one
    /// is active.
    Transfers(Vec<ClientTorrent>),
    /// The built-in client has files completely: they are ready for the library.
    FilesCompleted,
    Error(String),
}

/// Service configuration from the app.
#[derive(Clone, Debug)]
pub struct ServiceConfig {
    /// Data directory root (`.torrent` files go to `<root>/torrents/<source>/`).
    pub data_dir: PathBuf,
    /// The built-in client's default folder, for downloads without one (#361).
    pub default_folder: Option<PathBuf>,
    pub title_language: TitleLanguage,
    /// Off: adult shows are nowhere in the app, so they do not download by themselves either.
    pub show_adult: bool,
    /// AniList user name (`%user%`).
    pub username: String,
    /// Local time zone offset (east of UTC) for "today".
    pub utc_offset_secs: i32,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        ServiceConfig {
            data_dir: PathBuf::new(),
            default_folder: None,
            title_language: TitleLanguage::Romaji,
            show_adult: false,
            username: String::new(),
            utc_offset_secs: 0,
        }
    }
}

/// Smart/simple search request from the "Find torrents" drawer (9.7, 12.3).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchRequest {
    pub media_id: MediaId,
    /// Provider ids; the first is the main provider.
    pub providers: Vec<String>,
    pub smart: bool,
    pub options: SmartSearchOptions,
    /// Bypass the cache.
    pub fresh: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResponse {
    pub torrents: Vec<TorrentPreview>,
    /// Offline: cached results regardless of TTL (D-29).
    pub stale: bool,
    pub fetched_at: i64,
    /// The query the main provider was searched with (the smart query when smart search
    /// ran), for the drawer's empty state (#103).
    #[serde(default)]
    pub query: String,
    /// The smart query found nothing, so these are the plain title search's results
    /// (issue #50): a provider syntax change must not silently empty the drawer.
    #[serde(default)]
    pub broadened: bool,
}

/// Downloads wait for a closed API client (#285): a normal state like being offline, not a
/// failure. Shown on Torrents > Downloads with a "Start" button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientWait {
    pub client: ClientKind,
    /// Seiton started the client and waits for it to answer (else: waiting for the user).
    pub starting: bool,
    /// Downloads that need the client: queued or waiting for their file list.
    pub jobs: usize,
    /// An executable is known (configured or found), so "Start" can work.
    pub can_start: bool,
}

/// "Test" result for a feed URL (11.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedTest {
    pub item_count: usize,
    pub first_title: Option<String>,
    pub kind: crate::model::SourceKind,
}

// ---- state --------------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
struct FeedData {
    source_id: String,
    query: Option<String>,
    channel_title: String,
    items: Vec<TorrentItem>,
    fetched_at: Option<i64>,
    from_cache: bool,
    error: Option<String>,
}

#[derive(Default)]
struct Pending {
    manual_check: bool,
    search: Option<String>,
    reexamine: bool,
}

/// What the service knows about a client that does not answer (#285). One per client kind, so
/// jobs for two closed clients do not restart each other's wait (#256).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ClientDown {
    /// When Seiton last started its executable. Kept while the client stays away, so it is
    /// started by itself at most once per [`downloads::CLIENT_RESTART_SECS`].
    started_at: Option<i64>,
    /// Started less than [`downloads::CLIENT_START_SECS`] ago: waiting for it to answer.
    starting: bool,
    can_start: bool,
    /// The "downloads are waiting" notification was shown during this wait.
    notified: bool,
}

struct State {
    settings: TorrentSettings,
    secrets: ClientSecrets,
    config: ServiceConfig,
    online: bool,
    shutdown: bool,
    latest: Option<FeedData>,
    search: Option<FeedData>,
    feed: Arc<ExaminedFeed>,
    marks: HashMap<String, bool>,
    library: LibraryInfo,
    identifier: Option<Arc<dyn ReleaseIdentifier>>,
    next_feed_check: Option<i64>,
    /// When the next episode on the Schedule is searched for (#438); 0 = look again what is due.
    followed_at: Option<i64>,
    /// Episodes the user has to choose a release for (#438).
    choices: Vec<(MediaId, u32)>,
    pending: Pending,
    /// A manual check is running: further manual checks coalesce into it (2.3).
    manual_running: bool,
    /// The API clients that did not answer the last download that asked them (#256, #285).
    client_down: HashMap<ClientKind, ClientDown>,
    /// Until when each job in `AwaitingFiles` waits for its file list (#256). Memory only: after
    /// a restart the wait starts over.
    files_deadline: HashMap<i64, i64>,
    search_cache: HashMap<String, (i64, i64, SearchResponse)>,
}

struct Inner {
    db: TorrentDb,
    http: Arc<dyn Http>,
    local_http: Arc<dyn Http>,
    launcher: Arc<dyn Launcher>,
    clock: Arc<dyn Clock>,
    events: async_channel::Sender<TorrentEvent>,
    wake: Notify,
    /// Interrupts preemptable automatic work (2.3): a manual check, a feed search or shutdown.
    preempt: Notify,
    state: Mutex<State>,
    /// Held from reading the filter list to saving it, see `edit_filters`.
    filter_edit: Mutex<()>,
    clients: ClientCache,
    #[cfg(feature = "builtin-client")]
    builtin: crate::builtin::Builtin,
}

/// The torrent service. Cheap to clone.
#[derive(Clone)]
pub struct TorrentService {
    inner: Arc<Inner>,
}

/// Transfers panel actions (15.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferAction {
    Pause,
    Resume,
    Remove,
}

/// Seconds after startup before the first overdue feed check (D-26).
const STARTUP_FEED_DELAY: i64 = 15;

impl TorrentService {
    /// `http` fetches feeds (the app's proxied client); `local_http` talks to local clients.
    pub fn new(
        store: Store,
        http: Arc<dyn Http>,
        local_http: Arc<dyn Http>,
        launcher: Arc<dyn Launcher>,
        clock: Arc<dyn Clock>,
        config: ServiceConfig,
    ) -> seiton_store::Result<(Self, async_channel::Receiver<TorrentEvent>)> {
        let db = TorrentDb::open(store)?;
        let settings = db.settings();
        let (tx, rx) = async_channel::unbounded();
        #[cfg(feature = "builtin-client")]
        let builtin = crate::builtin::Builtin::new(
            db.clone(),
            clock.clone(),
            tx.clone(),
            config.data_dir.join("engine"),
            settings.clients.builtin.clone(),
        );
        let svc = TorrentService {
            inner: Arc::new(Inner {
                db,
                http,
                local_http,
                launcher,
                clock,
                events: tx,
                wake: Notify::new(),
                preempt: Notify::new(),
                state: Mutex::new(State {
                    settings,
                    secrets: ClientSecrets::default(),
                    config,
                    online: true,
                    shutdown: false,
                    latest: None,
                    search: None,
                    feed: Arc::new(ExaminedFeed::default()),
                    marks: HashMap::new(),
                    library: LibraryInfo::default(),
                    identifier: None,
                    next_feed_check: None,
                    followed_at: None,
                    choices: Vec::new(),
                    pending: Pending::default(),
                    manual_running: false,
                    client_down: HashMap::new(),
                    files_deadline: HashMap::new(),
                    search_cache: HashMap::new(),
                }),
                filter_edit: Mutex::new(()),
                clients: ClientCache::default(),
                #[cfg(feature = "builtin-client")]
                builtin,
            }),
        };
        Ok((svc, rx))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(|p| p.into_inner())
    }
    fn now(&self) -> i64 {
        self.inner.clock.now()
    }
    fn emit(&self, e: TorrentEvent) {
        let _ = self.inner.events.try_send(e);
    }
    fn wake(&self) {
        self.inner.wake.notify_one();
    }

    /// Wake the loop and interrupt a running automatic feed check.
    fn wake_preempting(&self) {
        self.inner.preempt.notify_waiters();
        self.wake();
    }

    /// User work is waiting, or the service is shutting down (see [`Self::preemptable`]).
    fn should_preempt(&self) -> bool {
        let st = self.state();
        st.shutdown || st.pending.manual_check || st.pending.search.is_some()
    }

    /// Run automatic work until it finishes (`Some`) or user work preempts it (`None`, 2.3). The
    /// future is dropped at an await point; the wrapped jobs only write after their network
    /// awaits, so an interrupted job leaves nothing half-written.
    async fn preemptable<T>(&self, job: impl std::future::Future<Output = T>) -> Option<T> {
        let mut job = std::pin::pin!(job);
        loop {
            let mut notified = std::pin::pin!(self.inner.preempt.notified());
            // Register before checking, so a preemption between the two is not lost.
            notified.as_mut().enable();
            if self.should_preempt() {
                return None;
            }
            tokio::select! {
                out = &mut job => return Some(out),
                _ = notified => {}
            }
        }
    }
    pub fn db(&self) -> &TorrentDb {
        &self.inner.db
    }
    fn settings_snapshot(&self) -> TorrentSettings {
        self.state().settings.clone()
    }
    fn report<T>(&self, r: seiton_store::Result<T>) -> Option<T> {
        r.map_err(|e| self.emit(TorrentEvent::Error(e.to_string())))
            .ok()
    }

    // ---- settings & environment -----------------------------------------------------------

    pub fn settings(&self) -> TorrentSettings {
        self.settings_snapshot()
    }

    /// Save settings (validated) and reschedule timers.
    pub fn set_settings(&self, s: TorrentSettings) {
        let s = s.validated();
        self.report(self.inner.db.save_settings(&s));
        let now = self.now();
        {
            let mut st = self.state();
            st.settings = s.clone();
            st.next_feed_check = s
                .discovery
                .auto_check
                .then(|| now + i64::from(s.discovery.check_interval_min) * 60);
            st.identifier = None;
            st.pending.reexamine = true;
            st.followed_at = Some(0);
        }
        #[cfg(feature = "builtin-client")]
        self.inner.builtin.set_settings(s.clients.builtin);
        // A path typed while downloads wait makes "Start" possible at once (#285).
        self.refresh_can_start();
        self.emit(TorrentEvent::SettingsChanged);
        self.wake();
    }

    /// Client passwords from the keyring.
    pub fn set_client_secrets(&self, s: ClientSecrets) {
        self.state().secrets = s;
    }

    pub fn set_config(&self, c: ServiceConfig) {
        let mut st = self.state();
        st.config = c;
        st.pending.reexamine = true;
        st.followed_at = Some(0);
        drop(st);
        self.wake();
    }

    /// Connectivity from the app (`SyncEvent::Connectivity`). Coming back online triggers
    /// overdue checks after a short delay (19).
    pub fn set_online(&self, online: bool) {
        let now = self.now();
        let mut st = self.state();
        let was = st.online;
        st.online = online;
        if online
            && !was
            && let Some(n) = st.next_feed_check.filter(|n| *n <= now)
        {
            st.next_feed_check = Some(n.max(now + 10));
        }
        drop(st);
        self.wake();
    }

    /// The list, progress or anime cache changed: re-identify and re-examine.
    pub fn list_changed(&self) {
        let mut st = self.state();
        st.identifier = None;
        st.pending.reexamine = true;
        st.followed_at = Some(0);
        drop(st);
        self.wake();
    }

    pub fn shutdown(&self) {
        self.state().shutdown = true;
        self.wake_preempting();
    }

    /// [`Self::shutdown`], and wait until the built-in client wrote its resume data. Quick when
    /// it is not running.
    pub async fn close(&self) {
        self.shutdown();
        #[cfg(feature = "builtin-client")]
        self.inner.builtin.close().await;
    }

    /// When the next automatic feed check runs (toolbar countdown).
    pub fn next_check_at(&self) -> Option<i64> {
        let st = self.state();
        let discovery = &st.settings.discovery;
        (discovery.auto_check && !discovery.source_id.is_empty())
            .then_some(st.next_feed_check)
            .flatten()
    }

    // ---- the loop (17) -------------------------------------------------------------------------

    /// Background loop: feed auto-check, episodes from the Schedule, download queue. Sleeps
    /// until the next deadline or a command.
    pub async fn run(&self) {
        self.startup();
        #[cfg(feature = "builtin-client")]
        tokio::spawn({
            let builtin = self.inner.builtin.clone();
            async move { builtin.run().await }
        });
        loop {
            if self.state().shutdown {
                break;
            }
            self.tick().await;
            if self.state().shutdown {
                break;
            }
            let next = self.next_wake();
            let now = self.now();
            match next {
                Some(at) => {
                    let secs = (at - now).clamp(0, 3600) as u64;
                    tokio::select! {
                        _ = self.inner.wake.notified() => {}
                        _ = tokio::time::sleep(Duration::from_secs(secs)) => {}
                    }
                }
                None => self.inner.wake.notified().await,
            }
        }
    }

    fn startup(&self) {
        let mut s = self.seed_filters();
        if !s.automatic.rules_migrated {
            s = self.migrate_rules(s);
        }
        if !s.automatic.filters_migrated {
            s = self.carry_filters(s);
        }
        self.report(self.inner.db.search_again(None, self.now()));
        self.report(self.inner.db.prune_downloads(self.now()));
        #[cfg(feature = "builtin-client")]
        self.remove_forgotten();
        let now = self.now();
        let last = self
            .current_source()
            .and_then(|src| self.inner.db.snapshot(&src.id, "").ok().flatten())
            .map(|s| s.fetched_at);
        let mut st = self.state();
        st.next_feed_check = s.discovery.auto_check.then(|| {
            let interval = i64::from(s.discovery.check_interval_min) * 60;
            match last {
                Some(l) if l + interval > now => l + interval,
                _ => now + STARTUP_FEED_DELAY,
            }
        });
        st.pending.reexamine = true;
        st.followed_at = Some(0);
    }

    /// The default filters for a new install. Returns the settings to go on with.
    fn seed_filters(&self) -> TorrentSettings {
        // The settings are read under the lock too: an edit just before it sets the flag.
        let _edit = self.filter_edit();
        let mut s = self.settings_snapshot();
        if !s.filter.filters_initialized
            && let Some(filters) = self.report(self.inner.db.filters())
        {
            if filters.is_empty() {
                self.report(self.inner.db.replace_filters(&filter::default_filters()));
            }
            s.filter.filters_initialized = true;
            self.report(self.inner.db.save_settings(&s));
            self.state().settings = s.clone();
        }
        s
    }

    /// #165: turn the removed auto-downloader's rules into Torrent preferences, once. Its
    /// switch carries over to automatic downloads (unless it only queued for approval), and a
    /// notice says what happened.
    fn migrate_rules(&self, mut s: TorrentSettings) -> TorrentSettings {
        let db = &self.inner.db;
        let (Some(rules), Some(profiles)) = (
            self.report(db.legacy_rules()),
            self.report(db.legacy_profiles()),
        ) else {
            return s;
        };
        if !rules.is_empty() {
            let lookup = self.anime_lookup();
            let m = crate::prefs::migrate_rules(&rules, &profiles, &lookup);
            let edit = self.filter_edit();
            // Not migrated without the saved filters: the next start tries again.
            let Some(mut filters) = self.report(db.filters()) else {
                return s;
            };
            let mut converted = Vec::new();
            for (id, p) in &m.prefs {
                crate::prefs::save(&mut filters, *id, p, &lookup);
                converted.push(
                    crate::model::AnimeLookup::anime(&lookup, *id)
                        .map_or_else(|| format!("Anime {}", id.0), |a| a.preferred_title.clone()),
                );
            }
            self.report(db.replace_filters(&filters));
            drop(edit);
            let turned_on = s.autodl.enabled
                && s.autodl.download_automatically
                && !m.prefs.is_empty()
                && !s.automatic.enabled;
            s.automatic.enabled |= turned_on;
            let mut notes = m.notes;
            if s.autodl.enabled && !s.autodl.download_automatically {
                notes.push(
                    "The auto-downloader only queued episodes for your approval; automatic \
                     downloads stay off until you turn them on."
                        .into(),
                );
            }
            if rules.iter().any(|r| !r.destination.trim().is_empty()) {
                notes.push(
                    "Downloads go to the anime's folder, else your download folder or library \
                     (Settings > Torrents), not to a folder per rule."
                        .into(),
                );
            }
            self.report(db.set_rules_notice(Some(&crate::repo::RulesNotice {
                converted,
                notes,
                turned_on,
                dropped: Vec::new(),
            })));
            self.emit(TorrentEvent::FiltersChanged);
        }
        s.automatic.rules_migrated = true;
        self.report(db.save_settings(&s));
        self.state().settings = s.clone();
        self.emit(TorrentEvent::SettingsChanged);
        s
    }

    /// The one-time notice about rules that became Torrent preferences (#165).
    pub fn rules_notice(&self) -> Option<crate::repo::RulesNotice> {
        self.inner.db.rules_notice()
    }

    pub fn dismiss_rules_notice(&self) {
        self.report(self.inner.db.set_rules_notice(None));
        self.emit(TorrentEvent::SettingsChanged);
    }

    fn next_wake(&self) -> Option<i64> {
        let (feed, followed) = {
            let st = self.state();
            let online = |at: Option<i64>| at.filter(|_| st.online);
            (online(st.next_feed_check), online(st.followed_at))
        };
        let download = self.inner.db.next_download_due().ok().flatten();
        [feed, followed, download].into_iter().flatten().min()
    }

    /// Everything due now.
    pub async fn tick(&self) {
        let (search, manual, reexamine) = {
            let mut st = self.state();
            let manual = std::mem::take(&mut st.pending.manual_check);
            // Marked together with the take, so a press while a feed search runs first
            // coalesces into this check too (2.3).
            st.manual_running |= manual;
            (
                st.pending.search.take(),
                manual,
                std::mem::take(&mut st.pending.reexamine),
            )
        };
        if reexamine {
            self.reexamine();
        }
        if let Some(q) = search {
            self.run_search(q).await;
        }
        if manual {
            self.check_feed(true).await;
            self.state().manual_running = false;
        }
        let now = self.now();
        let s = self.settings_snapshot();
        let (feed_due, online) = {
            let st = self.state();
            (st.next_feed_check.is_some_and(|t| t <= now), st.online)
        };
        if feed_due && s.discovery.auto_check {
            let done = !online || self.preemptable(self.check_feed(false)).await.is_some();
            if !done {
                self.emit(TorrentEvent::CheckFinished {
                    ok: true,
                    message: String::new(),
                });
            }
            // A pending manual check replaces the interrupted one; after a search the automatic
            // check stays due and runs on the next pass.
            if done || self.state().pending.manual_check {
                self.state().next_feed_check =
                    Some(self.now() + i64::from(s.discovery.check_interval_min) * 60);
            }
        }
        let followed = self.state().followed_at.is_some_and(|t| t <= now);
        if online && followed {
            self.run_followed().await;
        }
        self.process_downloads().await;
    }
}

#[cfg(test)]
mod tests;
