//! `TorrentService`: wires the pure modules to IO (sections 2.2, 6, 8.11, 14, 17, 19).
//!
//! Spawn [`TorrentService::run`] once on tokio; call the other methods from anywhere. Long
//! work (automatic downloads, the download queue) happens on the run loop, one job at a time;
//! commands only update state and wake it. The UI listens to [`TorrentEvent`]s and reads
//! snapshots (`downloads()`, `shows()`, ...).

use crate::clients::{ClientCache, ClientTorrent};
use crate::examine::ReleaseIdentifier;
use crate::model::{LibraryInfo, MediaId};
use crate::net::{BoxFuture, Http, HttpError, HttpRequest, HttpResponse, Launcher};
use crate::notify::Notification;
use crate::repo::TorrentDb;
use crate::search::{SmartSearchOptions, TorrentPreview};
#[cfg(feature = "builtin-client")]
use crate::settings::BuiltinProxyKind;
use crate::settings::{ClientKind, ClientSecrets, TorrentSettings};
use seiton_core::TitleLanguage;
use seiton_store::Store;
#[cfg(feature = "builtin-client")]
use seiton_store::settings::ProxySettings;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

mod automatic;
mod clients;
mod downloads;
mod hints;
mod search;
mod sources;
mod views;

pub use automatic::StreamSearchOutcome;
pub use search::{INSPECT_CONCURRENCY, INSPECT_PAUSE, InspectOutcome};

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

/// Files that the built-in client just finished downloading and verified as videos.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletedFiles {
    pub hash: String,
    pub media_id: Option<MediaId>,
    pub files: Vec<PathBuf>,
}

/// Outcome of a user-initiated download request (Releases card or Find torrents).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadResult {
    /// One or more downloads were added (or an on-hold release was started).
    Queued(usize),
    /// Already downloading/waiting; nothing changed.
    AlreadyActive,
    /// Would replace existing unfinished download(s), but the caller did not allow replacement
    /// (e.g. a download started between opening the list and clicking "Download").
    NeedsConfirmReplace,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TorrentEvent {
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
    SettingsChanged,
    /// What downloads by itself changed (#438): read `shows()`, `needs_choice()`,
    /// `followed_episodes()` and `searching_now()`.
    AutomaticChanged,
    /// Downloads started or stopped waiting for the API client, or it is being started
    /// (#285), or the built-in client stopped or started running; read `client_wait()`,
    /// `client_waits()` and `builtin_error()`.
    ClientWaitChanged,
    /// The built-in client's torrents changed (#361): at most once a second, and only while one
    /// is active.
    Transfers(Vec<ClientTorrent>),
    /// The built-in client has files completely: they are ready for the library.
    FilesCompleted(CompletedFiles),
    /// A download saved a new folder for this anime (D-37); re-read its user settings.
    AnimeFolderSet(MediaId),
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

/// Brings the stored episode mapping of an anime up to date, over the network when needed. A
/// failure leaves what is stored.
pub type MappingFetch = Arc<dyn Fn(MediaId) -> BoxFuture<'static, ()> + Send + Sync>;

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
/// failure. Shown on the Torrents page with a "Start" button.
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

// ---- state --------------------------------------------------------------------------------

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
    /// The app's proxy; `None` until the app has said it.
    #[cfg(feature = "builtin-client")]
    app_proxy: Option<ProxySettings>,
    config: ServiceConfig,
    online: bool,
    shutdown: bool,
    library: LibraryInfo,
    identifier: Option<Arc<dyn ReleaseIdentifier>>,
    /// When the next episode on the Schedule is searched for (#438); 0 = look again what is due.
    followed_at: Option<i64>,
    /// Episodes the user has to choose a release for (#438).
    choices: Vec<(MediaId, u32)>,
    /// Episodes Seiton is currently following by itself (window open, no pick needed, online).
    followed_now: Vec<(MediaId, u32, u32)>,
    /// Automatic search request currently in flight.
    searching_now: Option<(MediaId, u32, u32)>,
    mapping_fetch: Option<MappingFetch>,
    /// The API clients that did not answer the last download that asked them (#256, #285).
    client_down: HashMap<ClientKind, ClientDown>,
    /// Last transfer list seen per API client (for checking whether a `HandedOff` job finished).
    last_transfers: HashMap<ClientKind, Vec<ClientTorrent>>,
    /// Unnumbered torrents whose file list was already inspected this session (so extras-only
    /// or strangely named torrents are not re-fetched or re-parsed on every poll).
    checked_unknown_episodes: HashSet<(ClientKind, String)>,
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
    /// Interrupts a search for the Schedule's episodes: the app closes.
    closing: Notify,
    /// Serializes check-and-insert across concurrent searches and user picks.
    enqueue_lock: Mutex<()>,
    state: Mutex<State>,
    clients: ClientCache,
    #[cfg(feature = "builtin-client")]
    builtin: crate::builtin::Builtin,
}

/// The torrent service. Cheap to clone.
#[derive(Clone)]
pub struct TorrentService {
    inner: Arc<Inner>,
}

/// What can be done with torrents in a client (15.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferAction {
    Pause,
    Resume,
    /// Its files stay.
    Remove,
    RemoveWithFiles,
}

impl TorrentService {
    /// `http` fetches feeds (the app's proxied client); `local_http` never uses a proxy: it talks
    /// to local clients, and is the built-in client's without one.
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
                closing: Notify::new(),
                enqueue_lock: Mutex::new(()),
                state: Mutex::new(State {
                    settings,
                    secrets: ClientSecrets::default(),
                    #[cfg(feature = "builtin-client")]
                    app_proxy: None,
                    config,
                    online: true,
                    shutdown: false,
                    library: LibraryInfo::default(),
                    identifier: None,
                    followed_at: None,
                    choices: Vec::new(),
                    followed_now: Vec::new(),
                    searching_now: None,
                    mapping_fetch: None,
                    client_down: HashMap::new(),
                    last_transfers: HashMap::new(),
                    checked_unknown_episodes: HashSet::new(),
                    files_deadline: HashMap::new(),
                    search_cache: HashMap::new(),
                }),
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

    /// Run `job` until it finishes (`Some`) or the app closes (`None`): then it is dropped at an
    /// await point, so it only writes after its network awaits.
    async fn unless_closing<T>(&self, job: impl std::future::Future<Output = T>) -> Option<T> {
        let mut closing = std::pin::pin!(self.inner.closing.notified());
        // Register before checking, so a shutdown between the two is not lost.
        closing.as_mut().enable();
        if self.state().shutdown {
            return None;
        }
        tokio::select! {
            out = job => Some(out),
            _ = closing => None,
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

    /// Save settings (validated).
    pub fn set_settings(&self, s: TorrentSettings) {
        let s = s.validated();
        self.report(self.inner.db.save_settings(&s));
        if s.automatic.wishes != self.settings_snapshot().automatic.wishes {
            self.report(self.inner.db.search_again(None));
        }
        {
            let mut st = self.state();
            st.settings = s.clone();
            st.identifier = None;
            st.followed_at = Some(0);
        }
        #[cfg(feature = "builtin-client")]
        {
            self.follow_proxy();
            self.inner.builtin.set_settings(s.clients.builtin);
        }
        let moved = self
            .report(
                self.inner
                    .db
                    .move_waiting_downloads(s.download.client, self.now()),
            )
            .unwrap_or(0);
        // A path typed while downloads wait makes "Start" possible at once (#285).
        self.refresh_can_start();
        if moved > 0 {
            self.emit(TorrentEvent::DownloadsChanged);
        }
        self.emit(TorrentEvent::SettingsChanged);
        self.wake();
    }

    /// Client passwords from the keyring. At startup before [`Self::set_proxy`]: that of the
    /// built-in client's proxy counts too.
    pub fn set_client_secrets(&self, s: ClientSecrets) {
        self.state().secrets = s;
        #[cfg(feature = "builtin-client")]
        self.follow_proxy();
    }

    pub fn client_secrets(&self) -> ClientSecrets {
        self.state().secrets.clone()
    }

    /// The app's proxy (SET-ADV-01), password included, for the built-in client unless that has
    /// its own; the client does not start before this is called. A change applies at once.
    #[cfg(feature = "builtin-client")]
    pub fn set_proxy(&self, proxy: &ProxySettings) {
        self.state().app_proxy = Some(proxy.clone());
        self.follow_proxy();
    }

    /// How the built-in client tells the room left on a drive. Before [`Self::set_proxy`].
    #[cfg(feature = "builtin-client")]
    pub fn set_free_space(&self, free_space: crate::builtin::FreeSpace) {
        self.inner.builtin.set_free_space(free_space);
    }

    /// The built-in client's proxy, after a change of anything it depends on.
    #[cfg(feature = "builtin-client")]
    fn follow_proxy(&self) {
        let builtin = &self.inner.builtin;
        let before = {
            // Locked until the client has it, so the last change wins.
            let st = self.state();
            let Some(app) = &st.app_proxy else {
                return;
            };
            let own = &st.settings.clients.builtin.proxy;
            let proxy = own.effective(&st.secrets.builtin_proxy_password, app);
            let before = builtin.blocked();
            builtin.set_proxy(&proxy);
            before.filter(|why| builtin.blocked() != Some(why))
        };
        if let Some(why) = before {
            // The downloads that waited for it go on now.
            let retried = self
                .inner
                .db
                .retry_client_jobs(ClientKind::Builtin, why, self.now());
            if self.report(retried).unwrap_or(0) > 0 {
                self.emit(TorrentEvent::DownloadsChanged);
                self.wake();
            }
        }
    }

    /// Fetch a `.torrent` for a download with `client`: for the built-in one over its proxy, else
    /// over the app's connection.
    async fn fetch_for(
        &self,
        client: ClientKind,
        req: HttpRequest,
    ) -> Result<HttpResponse, HttpError> {
        #[cfg(feature = "builtin-client")]
        if client == ClientKind::Builtin {
            let direct = || match self.state().settings.clients.builtin.proxy.kind {
                // The app's own can still have the proxy the client must do without.
                BuiltinProxyKind::None => self.inner.local_http.clone(),
                _ => self.inner.http.clone(),
            };
            return self.inner.builtin.fetch(direct, req).await;
        }
        let _ = client;
        self.inner.http.send(req).await
    }

    /// How a search gets a missing episode mapping. Without it, only what is stored counts.
    pub fn set_mapping_fetch(&self, fetch: MappingFetch) {
        self.state().mapping_fetch = Some(fetch);
    }

    pub fn set_config(&self, c: ServiceConfig) {
        let mut st = self.state();
        st.config = c;
        st.followed_at = Some(0);
        drop(st);
        self.wake();
    }

    /// Connectivity from the app (`SyncEvent::Connectivity`); what became due offline is looked
    /// for once back online (19).
    pub fn set_online(&self, online: bool) {
        let mut changed = false;
        {
            let mut st = self.state();
            if st.online != online {
                st.online = online;
                if online {
                    st.followed_at = Some(0);
                } else if !st.followed_now.is_empty() {
                    st.followed_now.clear();
                    changed = true;
                }
            }
        }
        if changed {
            self.emit(TorrentEvent::AutomaticChanged);
        }
        self.wake();
    }

    /// The list, progress or anime cache changed: identify releases anew.
    pub fn list_changed(&self) {
        let mut st = self.state();
        st.identifier = None;
        st.followed_at = Some(0);
        drop(st);
        self.wake();
    }

    pub fn shutdown(&self) {
        self.state().shutdown = true;
        self.inner.closing.notify_waiters();
        self.wake();
    }

    /// [`Self::shutdown`], and wait until the built-in client wrote its resume data. Quick when
    /// it is not running.
    pub async fn close(&self) {
        self.shutdown();
        #[cfg(feature = "builtin-client")]
        self.inner.builtin.close().await;
    }

    // ---- the loop (17) -------------------------------------------------------------------------

    /// Background loop: episodes from the Schedule and the download queue. Sleeps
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
        let mut s = self.settings_snapshot();
        if !s.automatic.rules_migrated {
            s = self.migrate_rules(s);
        }
        if !s.automatic.filters_migrated {
            self.carry_filters(s);
        }
        let client = self.settings_snapshot().download.client;
        if self
            .report(self.inner.db.move_waiting_downloads(client, self.now()))
            .unwrap_or(0)
            > 0
        {
            self.emit(TorrentEvent::DownloadsChanged);
        }
        self.report(self.inner.db.prune_tracked(self.now()));
        self.report(self.inner.db.prune_downloads(self.now()));
        #[cfg(feature = "builtin-client")]
        {
            self.remove_forgotten();
            self.adopt_builtin_torrents();
        }
        self.state().followed_at = Some(0);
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

    /// Find an active built-in download covering `(media_id, episode)` for play-while-downloading
    /// (#399).
    #[cfg(feature = "builtin-client")]
    pub fn downloading_episode(
        &self,
        media_id: MediaId,
        episode: u32,
    ) -> Option<crate::builtin::DownloadingFile> {
        if self.state().settings.download.client != ClientKind::Builtin {
            return None;
        }
        let downloads = self.downloads();
        self.inner
            .builtin
            .find_downloading_file(media_id, episode, |hash| {
                downloads
                    .iter()
                    .filter(|d| {
                        d.media_id == Some(media_id)
                            && (d.info_hash.as_deref())
                                .is_some_and(|h| h.eq_ignore_ascii_case(hash))
                    })
                    .map(|d| d.episodes_list())
                    .find(|episodes| !episodes.is_empty())
            })
    }

    /// Open a local HTTP Range stream for a file in the built-in torrent client (#398).
    #[cfg(feature = "builtin-client")]
    pub async fn open_stream(
        &self,
        hash: &str,
        file_index: usize,
    ) -> crate::clients::ClientResult<crate::builtin::StreamHandle> {
        self.inner.builtin.open_stream(hash, file_index).await
    }

    /// Let the torrent of a stream go on when it is paused and the player waits for it.
    #[cfg(feature = "builtin-client")]
    pub fn resume_stream(&self, hash: &str) {
        self.inner.builtin.resume_stream(hash);
    }

    fn next_wake(&self) -> Option<i64> {
        let followed = {
            let st = self.state();
            st.followed_at.filter(|_| st.online)
        };
        let download = self.inner.db.next_download_due().ok().flatten();
        [followed, download].into_iter().flatten().min()
    }

    /// Everything due now.
    pub async fn tick(&self) {
        let due = {
            let now = self.now();
            let st = self.state();
            st.online && st.followed_at.is_some_and(|t| t <= now)
        };
        if due {
            self.run_followed().await;
        }
        self.process_downloads().await;
    }
}

#[cfg(test)]
mod tests;
