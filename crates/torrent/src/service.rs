//! `TorrentService`: wires the pure modules to IO (sections 2.2, 6, 13, 14, 17, 19).
//!
//! Spawn [`TorrentService::run`] once on tokio; call the other methods from anywhere. Long
//! work (feed checks, auto-downloader runs, the download queue) happens on the run loop, one
//! job at a time; commands only update state and wake it. The UI listens to
//! [`TorrentEvent`]s and reads snapshots ([`TorrentService::feed`], `downloads()`, ...).

use crate::autodl::{
    Action, AutoDlItem, AutoDlProfile, AutoDlRule, NormalizedTorrent, RunInput, SimulationResult,
    plan_delayed, plan_run, release_group_to_resolutions, validate_profile, validate_rule,
};
use crate::clients::{
    AddOutcome, AddRequest, ClientBackend, ClientCache, ClientError, ClientTorrent,
};
use crate::download::{
    DownloadOrigin, DownloadRequest, DownloadState, FileSelection, JobError, download_path,
    is_forbidden_destination, is_magnet, retry_delay, sort_for_download, torrent_file_name,
    validate_torrent_response,
};
use crate::examine::{ExamineContext, ReleaseIdentifier, apply_marks, examine, refilter};
use crate::feed::{FeedError, extract_all, parse_rss};
use crate::filter::{self, Filter};
use crate::lookup::{StoreSnapshot, analyzer_media, mapping_offset, smart_select};
use crate::magnet::{build_magnet, extract_info_hash};
use crate::model::{
    AnimeLookup, ArchiveSet, ExaminedFeed, FeedSource, MediaId, SnapshotLookup, TorrentItem,
};
use crate::net::{FeedFetch, Http, HttpRequest, Launcher, fetch_feed};
use crate::notify::{self, Notification};
use crate::repo::{AnimePrefs, ArchiveEntry, Snapshot, TorrentDb};
use crate::search::{
    ProviderTorrent, QuerySyntax, SearchMedia, SmartSearchOptions, TorrentPreview, animetosho_url,
    merge_results, nyaa_url, preview, provider_settings, search_cache_ttl, search_url,
    simple_cache_key, smart_cache_key, smart_query,
};
use crate::settings::{ClientKind, ClientSecrets, NewAction, TorrentSettings};
use crate::util::{sha1_hex, url_host};
use seiton_core::{AiringStatus, FuzzyDate, TitleLanguage};
use seiton_store::Store;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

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

/// Auto-downloader run summary.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSummary {
    pub downloaded: usize,
    pub queued: usize,
    pub delayed: usize,
    /// Status text ("Auto-downloader waiting for connection", errors...).
    pub message: String,
}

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
    AutoDlRunStarted,
    AutoDlRunFinished(RunSummary),
    /// Rules, profiles or queue items changed.
    AutoDlChanged,
    Error(String),
}

/// Service configuration from the app.
#[derive(Clone, Debug)]
pub struct ServiceConfig {
    /// Data directory root (`.torrent` files go to `<root>/torrents/<source>/`).
    pub data_dir: PathBuf,
    pub title_language: TitleLanguage,
    /// AniList user name (`%user%`).
    pub username: String,
    /// Local time zone offset (east of UTC) for "today".
    pub utc_offset_secs: i32,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        ServiceConfig {
            data_dir: PathBuf::new(),
            title_language: TitleLanguage::Romaji,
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

/// The query provider `p` is searched with; [`TorrentService::provider_search`] builds its
/// URLs from the same text. A smart search's absolute-number fallback is not included.
fn provider_query(p: &FeedSource, media: &SearchMedia, req: &SearchRequest) -> String {
    if req.smart && provider_settings(&p.id, p.search_url.is_some()).can_smart_search {
        return smart_query(media, &req.options, QuerySyntax::for_provider(&p.id)).0;
    }
    if !req.options.query.trim().is_empty() {
        return req.options.query.clone();
    }
    if p.search_url.as_ref().is_some_and(|t| t.contains("%title%")) {
        crate::search::clean_media_title(&media.romaji_title)
    } else {
        media.romaji_title.clone()
    }
}

/// "Test" result for a feed URL (11.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedTest {
    pub item_count: usize,
    pub first_title: Option<String>,
    pub kind: crate::model::SourceKind,
}

/// Cache page rows (11.6).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub torrent_files: (usize, u64),
    pub history: usize,
    pub feed_cache: (usize, u64),
    pub search_cache: (usize, u64),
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
    autodl: bool,
    reexamine: bool,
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
    available: HashMap<MediaId, HashSet<u32>>,
    identifier: Option<Arc<dyn ReleaseIdentifier>>,
    next_feed_check: Option<i64>,
    next_autodl: Option<i64>,
    pending: Pending,
    /// A manual check is running: further manual checks coalesce into it (2.3).
    manual_running: bool,
    /// Memory-only archive when `archive_limit == 0`.
    memory_archive: ArchiveSet,
    client_offline_notified: bool,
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
    clients: ClientCache,
}

/// The torrent service. Cheap to clone.
#[derive(Clone)]
pub struct TorrentService {
    inner: Arc<Inner>,
}

/// `kv` key of the released-episode hints (7.6): JSON `{media id: episode}`.
const RELEASED_KEY: &str = "torrent.released_episodes";

/// Transfers panel actions (15.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferAction {
    Pause,
    Resume,
    Remove,
}

/// Status of an auto-downloader run interrupted by a manual check or search (2.3).
pub const AUTODL_INTERRUPTED: &str = "Auto-downloader run interrupted; it runs again shortly.";

/// Seconds after startup before the first overdue feed check (D-26) / auto-downloader run.
const STARTUP_FEED_DELAY: i64 = 15;
const STARTUP_AUTODL_DELAY: i64 = 30;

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
                    available: HashMap::new(),
                    identifier: None,
                    next_feed_check: None,
                    next_autodl: None,
                    pending: Pending::default(),
                    manual_running: false,
                    memory_archive: ArchiveSet::default(),
                    client_offline_notified: false,
                    search_cache: HashMap::new(),
                }),
                clients: ClientCache::default(),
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

    /// Wake the loop and interrupt a running automatic feed check or auto-downloader run.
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
            let autodl_was = st.settings.autodl.enabled;
            st.settings = s.clone();
            st.next_feed_check = s
                .discovery
                .auto_check
                .then(|| now + i64::from(s.discovery.check_interval_min) * 60);
            st.next_autodl = if !s.autodl.enabled {
                None
            } else if !autodl_was {
                Some(now + STARTUP_AUTODL_DELAY)
            } else {
                Some(now + i64::from(s.autodl.interval_min) * 60)
            };
            st.identifier = None;
            st.pending.reexamine = true;
        }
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
        drop(st);
        self.wake();
    }

    /// Connectivity from the app (`SyncEvent::Connectivity`). Coming back online triggers
    /// overdue checks after a short delay (13.11, 19).
    pub fn set_online(&self, online: bool) {
        let now = self.now();
        let mut st = self.state();
        let was = st.online;
        st.online = online;
        if online && !was {
            if let Some(n) = st.next_feed_check.filter(|n| *n <= now) {
                st.next_feed_check = Some(n.max(now + 10));
            }
            if st.settings.autodl.enabled {
                st.next_autodl = Some(now + 10);
            }
        }
        drop(st);
        self.wake();
    }

    /// The list, progress or anime cache changed: re-identify and re-examine.
    pub fn list_changed(&self) {
        let mut st = self.state();
        st.identifier = None;
        st.pending.reexamine = true;
        drop(st);
        self.wake();
    }

    /// Library episode availability (`LibraryIndex::available`) by anime.
    pub fn set_library_availability(&self, available: HashMap<MediaId, Vec<u32>>) {
        let mut st = self.state();
        st.available = available
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().collect()))
            .collect();
        st.pending.reexamine = true;
        drop(st);
        self.wake();
    }

    /// A library scan finished: drop downloaded auto-downloader items that are now present
    /// (`CleanUpDownloadedItems`).
    pub fn library_scanned(&self) {
        let available = self.state().available.clone();
        if let Some(n) = self.report(
            self.inner
                .db
                .cleanup_downloaded_items(|m, e| available.get(&m).is_some_and(|s| s.contains(&e))),
        ) && n > 0
        {
            self.emit(TorrentEvent::AutoDlChanged);
        }
    }

    pub fn shutdown(&self) {
        self.state().shutdown = true;
        self.wake_preempting();
    }

    /// When the next automatic feed check runs (toolbar countdown).
    pub fn next_check_at(&self) -> Option<i64> {
        let st = self.state();
        st.settings
            .discovery
            .auto_check
            .then_some(st.next_feed_check)
            .flatten()
    }

    // ---- feed page commands ----------------------------------------------------------------

    /// The visible feed (latest or search results).
    pub fn feed(&self) -> Arc<ExaminedFeed> {
        self.state().feed.clone()
    }

    /// "Check new torrents" (manual; clears a search view).
    /// Preempts a running automatic check or auto-downloader run; a press while a manual check
    /// runs is coalesced into it (2.3).
    pub fn check_now(&self) {
        let mut st = self.state();
        st.search = None;
        if st.manual_running {
            return;
        }
        st.pending.manual_check = true;
        drop(st);
        self.wake_preempting();
    }

    /// Ctrl+click: show the cached latest feed without network.
    pub fn reload_cached(&self) {
        let mut st = self.state();
        st.search = None;
        st.latest = None;
        st.pending.reexamine = true;
        drop(st);
        self.wake();
    }

    /// Feed search for a title (9.6).
    pub fn search(&self, title: &str) {
        let title = title.trim().to_string();
        if title.is_empty() {
            return self.clear_search();
        }
        self.emit(TorrentEvent::Status(format!(
            "Searching torrents for \"{title}\"..."
        )));
        self.state().pending.search = Some(title);
        self.wake_preempting();
    }

    /// Feed search with the anime's search title (6.3, MEDIA-13).
    pub fn search_anime(&self, id: MediaId) {
        let title = self.anime_lookup().anime(id).map(|a| a.search_title());
        if let Some(t) = title {
            self.search(&t);
        }
    }

    /// Close the search chip: back to the latest feed.
    pub fn clear_search(&self) {
        let mut st = self.state();
        st.search = None;
        st.pending.reexamine = true;
        drop(st);
        self.wake();
    }

    /// Check (`true`) or uncheck rows (session only).
    pub fn mark(&self, keys: &[String], checked: bool) {
        let mut st = self.state();
        for k in keys {
            st.marks.insert(k.clone(), checked);
        }
        let mut feed = (*st.feed).clone();
        apply_marks(&mut feed.items, &st.marks);
        st.feed = Arc::new(feed);
        let n = st.feed.marked().count();
        drop(st);
        self.emit(TorrentEvent::FeedChanged);
        self.emit(TorrentEvent::Status(if n == 1 {
            "Marked 1 torrent.".into()
        } else {
            format!("Marked {n} torrents.")
        }));
    }

    /// "Discard" (context menu) / "Discard marked" (toolbar): archive and uncheck.
    pub fn discard(&self, keys: &[String]) {
        let items: Vec<_> = {
            let st = self.state();
            keys.iter()
                .filter_map(|k| st.feed.find(k).cloned())
                .collect()
        };
        if items.is_empty() {
            return;
        }
        let now = self.now();
        let entries: Vec<ArchiveEntry> = items
            .iter()
            .map(|i| archive_entry(&i.item, i.media_id, i.episode, "discarded", now))
            .collect();
        self.archive_add(&entries);
        let mut st = self.state();
        for k in keys {
            st.marks.remove(k);
        }
        st.pending.reexamine = true;
        drop(st);
        self.emit(TorrentEvent::ArchiveChanged);
        self.wake();
    }

    pub fn discard_marked(&self) {
        let keys: Vec<String> = self.feed().marked().map(|i| i.item.key.clone()).collect();
        self.discard(&keys);
    }

    /// Quick filter "Discard all torrents for this anime" (D-17: the clicked row's anime).
    pub fn discard_all_for_anime(&self, key: &str) {
        let Some(id) = self.feed().find(key).and_then(|i| i.media_id) else {
            return;
        };
        let mut filters = self.filters();
        let lookup = self.anime_lookup();
        if filter::add_discard_filter(&mut filters, id, &lookup) {
            self.set_filters(filters);
        }
    }

    /// Quick filter "Select this fansub group for this anime".
    pub fn select_fansub(&self, key: &str) {
        let Some(item) = self.feed().find(key).cloned() else {
            return;
        };
        let (Some(id), group) = (item.media_id, item.parsed.release_group.clone()) else {
            return;
        };
        if group.is_empty() {
            return;
        }
        self.set_fansub_filter(id, &group, &item.parsed.video_resolution);
    }

    /// Download items by key (Enter / double-click / context menu), whatever their state.
    pub fn download(&self, keys: &[String]) {
        let feed = self.feed();
        let items: Vec<_> = keys.iter().filter_map(|k| feed.find(k)).collect();
        self.enqueue_examined(&items, DownloadOrigin::Manual);
    }

    /// "Download marked torrents" (14.1 ordering).
    pub fn download_marked(&self) {
        let feed = self.feed();
        let mut items: Vec<_> = feed.marked().collect();
        sort_for_download(&mut items, &self.settings_snapshot().download);
        self.enqueue_examined(&items, DownloadOrigin::Manual);
    }

    fn enqueue_examined(&self, items: &[&crate::model::ExaminedItem], origin: DownloadOrigin) {
        let s = self.settings_snapshot();
        let lookup = self.anime_lookup();
        let now = self.now();
        let mut n = 0;
        for it in items {
            let anime = it.media_id.and_then(|id| lookup.anime(id));
            let mut req = DownloadRequest::from_item(&it.item, it.media_id, it.episode, origin);
            if let Some((p, assign)) = download_path(anime, &it.parsed.title, &s.download) {
                req.destination = Some(p);
                req.assign_folder = assign;
            }
            req.client = s.download.client;
            if self
                .report(self.inner.db.enqueue_download(&req, now))
                .flatten()
                .is_some()
            {
                n += 1;
            }
        }
        if n > 0 {
            self.emit(TorrentEvent::DownloadsChanged);
            self.wake();
        }
    }

    // ---- filters ---------------------------------------------------------------------------

    pub fn filters(&self) -> Vec<Filter> {
        self.inner.db.filters().unwrap_or_default()
    }

    /// Replace the filter list (settings OK, import). Re-examines.
    pub fn set_filters(&self, filters: Vec<Filter>) {
        let filters: Vec<Filter> = filters.into_iter().map(Filter::normalized).collect();
        self.report(self.inner.db.replace_filters(&filters));
        let mut st = self.state();
        if !st.settings.filter.filters_initialized {
            st.settings.filter.filters_initialized = true;
            let s = st.settings.clone();
            drop(st);
            self.report(self.inner.db.save_settings(&s));
            st = self.state();
        }
        st.pending.reexamine = true;
        drop(st);
        self.emit(TorrentEvent::FiltersChanged);
        self.wake();
    }

    /// "Reset filters": the six defaults.
    pub fn reset_filters(&self) {
        self.set_filters(filter::default_filters());
    }

    pub fn fansub_groups(&self, id: MediaId) -> Vec<String> {
        filter::fansub_groups(&self.filters(), id)
    }

    pub fn set_fansub_filter(&self, id: MediaId, group: &str, resolution: &str) -> bool {
        let mut filters = self.filters();
        let lookup = self.anime_lookup();
        let changed = filter::set_fansub_filter(&mut filters, id, group, resolution, &lookup);
        if changed {
            self.set_filters(filters);
        }
        changed
    }

    /// Decision trace for one item ("Why is this item selected?").
    pub fn explain(&self, key: &str) -> Vec<crate::model::FilterTrace> {
        let feed = self.feed();
        let Some(item) = feed.find(key) else {
            return Vec::new();
        };
        let lookup = self.anime_lookup();
        let filters = self.filters();
        let archive = self.archive_set();
        let s = self.settings_snapshot();
        let user = self.state().config.username.clone();
        let ident = crate::examine::NoIdentifier;
        let ctx = ExamineContext {
            anime: &lookup,
            identifier: &ident,
            filters: &filters,
            filters_enabled: s.filter.enabled,
            archive: &archive,
            debug_trace: true,
            user: &user,
        };
        // Re-run the whole feed so preferences see their siblings.
        let mut items = feed.items.clone();
        refilter(&mut items, &ctx);
        items
            .into_iter()
            .find(|i| i.item.key == key)
            .map(|i| i.trace)
            .unwrap_or_else(|| item.trace.clone())
    }

    // ---- archive ---------------------------------------------------------------------------

    pub fn archive(&self) -> Vec<ArchiveEntry> {
        self.inner.db.archive().unwrap_or_default()
    }

    pub fn archive_remove(&self, ids: &[i64]) {
        self.report(self.inner.db.archive_remove(ids));
        self.state().pending.reexamine = true;
        self.emit(TorrentEvent::ArchiveChanged);
        self.wake();
    }

    pub fn archive_clear(&self) {
        self.report(self.inner.db.archive_clear());
        let mut st = self.state();
        st.memory_archive = ArchiveSet::default();
        st.pending.reexamine = true;
        drop(st);
        self.emit(TorrentEvent::ArchiveChanged);
        self.wake();
    }

    fn archive_add(&self, entries: &[ArchiveEntry]) {
        let limit = self.state().settings.filter.archive_limit;
        if limit == 0 {
            let mut st = self.state();
            for e in entries {
                st.memory_archive.titles.insert(e.title.clone());
                if let Some(h) = &e.info_hash {
                    st.memory_archive.hashes.insert(h.to_ascii_lowercase());
                }
            }
        } else {
            self.report(self.inner.db.archive_add(entries, limit));
        }
    }

    fn archive_set(&self) -> ArchiveSet {
        let mut s = self.inner.db.archive_set().unwrap_or_default();
        let st = self.state();
        s.titles.extend(st.memory_archive.titles.iter().cloned());
        s.hashes.extend(st.memory_archive.hashes.iter().cloned());
        s
    }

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
        for t in torrents {
            let mut req =
                DownloadRequest::from_item(&t.item, media_id, None, DownloadOrigin::Search);
            req.destination = destination.clone();
            req.file_selection = selection.clone();
            req.add_to_list = add_to_list && media_id.is_some();
            req.client = s.download.client;
            self.report(self.inner.db.enqueue_download(&req, now));
        }
        self.emit(TorrentEvent::DownloadsChanged);
        self.wake();
    }

    // ---- auto-downloader -------------------------------------------------------------------

    pub fn rules(&self) -> Vec<AutoDlRule> {
        self.inner.db.rules().unwrap_or_default()
    }

    /// Validate and save a rule; returns its id.
    pub fn save_rule(&self, rule: AutoDlRule) -> Result<i64, String> {
        validate_rule(&rule)?;
        let mut rule = rule;
        if rule.comparison_title.trim().is_empty() {
            rule.comparison_title = self
                .anime_lookup()
                .anime(rule.media_id)
                .map(|a| a.romaji_title.clone())
                .unwrap_or_default();
        }
        let id = self
            .inner
            .db
            .save_rule(&rule, self.now())
            .map_err(|e| e.to_string())?;
        self.emit(TorrentEvent::AutoDlChanged);
        Ok(id)
    }

    pub fn delete_rule(&self, id: i64) {
        self.report(self.inner.db.delete_rule(id));
        self.emit(TorrentEvent::AutoDlChanged);
    }

    /// "Remove no longer airing media": rules whose media is FINISHED.
    pub fn remove_finished_rules(&self) -> usize {
        let lookup = self.anime_lookup();
        let mut n = 0;
        for r in self.rules() {
            if lookup
                .anime(r.media_id)
                .is_some_and(|a| a.status == Some(AiringStatus::Finished))
            {
                self.report(self.inner.db.delete_rule(r.id));
                n += 1;
            }
        }
        self.emit(TorrentEvent::AutoDlChanged);
        n
    }

    pub fn profiles(&self) -> Vec<AutoDlProfile> {
        self.inner.db.profiles().unwrap_or_default()
    }

    pub fn save_profile(&self, p: AutoDlProfile) -> Result<i64, String> {
        validate_profile(&p)?;
        let id = self.inner.db.save_profile(&p).map_err(|e| e.to_string())?;
        self.emit(TorrentEvent::AutoDlChanged);
        Ok(id)
    }

    pub fn delete_profile(&self, id: i64) {
        self.report(self.inner.db.delete_profile(id));
        self.emit(TorrentEvent::AutoDlChanged);
    }

    pub fn autodl_items(&self) -> Vec<AutoDlItem> {
        self.inner.db.items().unwrap_or_default()
    }

    pub fn remove_autodl_item(&self, id: i64) {
        self.report(self.inner.db.delete_item(id));
        self.emit(TorrentEvent::AutoDlChanged);
    }

    /// Queue tab "Download": hand a manual item to the client with its rule's destination.
    pub fn download_autodl_item(&self, id: i64) {
        let Some(item) = self.autodl_items().into_iter().find(|i| i.id == id) else {
            return;
        };
        let rules = self.rules();
        let dest = rules
            .iter()
            .find(|r| r.id == item.rule_id)
            .map(|r| r.destination.clone());
        let torrent = item
            .torrent()
            .map(|t| t.item)
            .unwrap_or_else(|| TorrentItem {
                title: item.torrent_name.clone(),
                link: item.link.clone(),
                magnet: Some(item.magnet.clone()).filter(|m| !m.is_empty()),
                info_hash: Some(item.hash.clone()).filter(|h| !h.is_empty()),
                ..Default::default()
            });
        self.enqueue_rule_download(&torrent, &item, dest);
        self.emit(TorrentEvent::DownloadsChanged);
        self.wake();
    }

    fn enqueue_rule_download(&self, t: &TorrentItem, item: &AutoDlItem, dest: Option<PathBuf>) {
        let mut req = DownloadRequest::from_item(
            t,
            Some(item.media_id),
            Some((item.episode, item.episode)),
            DownloadOrigin::Rule,
        );
        req.rule_id = Some(item.rule_id);
        req.autodl_item_id = Some(item.id);
        req.destination = dest;
        req.client = self.settings_snapshot().download.client;
        self.report(self.inner.db.enqueue_download(&req, self.now()));
    }

    /// "Check RSS feed": run the auto-downloader now.
    pub fn run_autodl_now(&self) {
        self.state().pending.autodl = true;
        self.wake();
    }

    /// Simulation for one rule (13.10): nothing is written.
    pub async fn simulate(&self, rule_id: i64) -> Vec<SimulationResult> {
        self.autodl_run(true, Some(vec![rule_id])).await.1
    }

    // ---- per-anime prefs, sources, cache ------------------------------------------------------

    pub fn anime_prefs(&self, id: MediaId) -> AnimePrefs {
        self.inner.db.anime_prefs(id).unwrap_or_default()
    }

    pub fn set_anime_prefs(&self, id: MediaId, p: AnimePrefs) {
        self.report(self.inner.db.set_anime_prefs(id, &p));
    }

    pub fn sources(&self) -> Vec<FeedSource> {
        self.inner.db.sources().unwrap_or_default()
    }

    pub fn save_source(&self, s: FeedSource) {
        self.report(self.inner.db.save_source(&s));
    }

    pub fn delete_source(&self, id: &str) {
        self.report(self.inner.db.delete_source(id));
    }

    fn torrent_dir(&self, source_id: &str) -> PathBuf {
        let st = self.state();
        let custom = st.settings.download.torrent_file_dir.trim().to_string();
        if custom.is_empty() {
            st.config
                .data_dir
                .join("torrents")
                .join(crate::util::sanitize_file_name(source_id))
        } else {
            PathBuf::from(custom)
        }
    }

    fn torrent_root(&self) -> PathBuf {
        let st = self.state();
        let custom = st.settings.download.torrent_file_dir.trim().to_string();
        if custom.is_empty() {
            st.config.data_dir.join("torrents")
        } else {
            PathBuf::from(custom)
        }
    }

    pub fn cache_stats(&self) -> CacheStats {
        let mut files = (0usize, 0u64);
        let mut stack = vec![self.torrent_root()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "torrent") {
                    files.0 += 1;
                    files.1 += e.metadata().map_or(0, |m| m.len());
                }
            }
        }
        CacheStats {
            torrent_files: files,
            history: self.archive().len(),
            feed_cache: self.inner.db.snapshot_stats(false).unwrap_or_default(),
            search_cache: self.inner.db.snapshot_stats(true).unwrap_or_default(),
        }
    }

    pub fn clear_torrent_files(&self) {
        let mut stack = vec![self.torrent_root()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "torrent") {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
    }

    pub fn clear_feed_cache(&self, search: bool) {
        self.report(self.inner.db.clear_snapshots(search));
        if search {
            self.state().search_cache.clear();
        }
    }

    /// Test a feed URL (Discovery "Test" button).
    pub async fn test_feed(&self, url: &str) -> Result<FeedTest, String> {
        let body = match fetch_feed(self.inner.http.as_ref(), url, None, None)
            .await
            .map_err(|e| e.message)?
        {
            FeedFetch::Body { body, .. } => body,
            FeedFetch::NotModified => String::new(),
        };
        let feed = parse_rss(&body).map_err(|e| feed_error_text(&e, url))?;
        let kind = crate::feed::detect_source(if feed.link.is_empty() {
            url
        } else {
            &feed.link
        });
        Ok(FeedTest {
            item_count: feed.items.len(),
            first_title: feed.items.first().map(|i| i.title.clone()),
            kind,
        })
    }

    /// "Test connection" for an API client: version or error text.
    pub async fn test_client(&self, kind: ClientKind) -> Result<String, String> {
        let client = self.client_for(kind).ok_or("Not an API client")?;
        client.test().await.map_err(|e| e.to_string())
    }

    /// Files inside a `.torrent` link ("Select files...", 14.6). Magnets have no list.
    pub async fn torrent_files(
        &self,
        link: &str,
    ) -> Result<Vec<crate::magnet::TorrentFileEntry>, String> {
        if link.is_empty() || link.starts_with("magnet:") {
            return Err("The file list is only available for .torrent links.".into());
        }
        let req = HttpRequest {
            max_bytes: 5 * 1024 * 1024,
            ..HttpRequest::get(link).header("Accept", "application/x-bittorrent, */*")
        };
        let resp = self.inner.http.send(req).await.map_err(|e| e.to_string())?;
        validate_torrent_response(
            link,
            resp.status,
            resp.header("content-type"),
            resp.header("content-disposition").is_some(),
            &resp.body,
        )
        .map(|m| m.files)
        .map_err(|e| e.message().to_string())
    }

    /// Torrents in the configured API client (15.4 "Transfers"); `Ok(None)` when the
    /// client is an external application.
    pub async fn transfers(&self) -> Result<Option<Vec<ClientTorrent>>, String> {
        let kind = self.settings_snapshot().download.client;
        let Some(client) = self.client_for(kind) else {
            return Ok(None);
        };
        client.list().await.map(Some).map_err(|e| e.to_string())
    }

    /// Pause, resume or remove (keeping the files) a transfer of the API client.
    pub async fn transfer_action(
        &self,
        hash: String,
        action: TransferAction,
    ) -> Result<(), String> {
        let kind = self.settings_snapshot().download.client;
        let client = self.client_for(kind).ok_or("Not an API client")?;
        let r = match action {
            TransferAction::Pause => client.pause(vec![hash]).await,
            TransferAction::Resume => client.resume(vec![hash]).await,
            TransferAction::Remove => client.remove(vec![hash], false).await,
        };
        r.map_err(|e| e.to_string())
    }

    /// The API client for `kind`, cached per settings (#6).
    fn client_for(&self, kind: ClientKind) -> Option<Arc<dyn ClientBackend>> {
        let (clients, secrets) = {
            let st = self.state();
            (st.settings.clients.clone(), st.secrets.clone())
        };
        self.inner
            .clients
            .get(&self.inner.local_http, kind, &clients, &secrets)
    }

    // ---- lookup / examine ------------------------------------------------------------------

    fn store_snapshot(&self) -> StoreSnapshot {
        StoreSnapshot::read(
            self.inner.db.store(),
            self.inner.db.all_anime_prefs().unwrap_or_default(),
        )
    }

    /// Current anime views (built from the store).
    pub fn anime_lookup(&self) -> SnapshotLookup {
        let (lang, available) = {
            let st = self.state();
            (st.config.title_language, st.available.clone())
        };
        self.store_snapshot().lookup(lang, &available)
    }

    fn today(&self) -> FuzzyDate {
        let off = self.state().config.utc_offset_secs;
        seiton_core::date::local_today(self.now(), off)
    }

    fn identifier(&self, snap: &StoreSnapshot) -> Arc<dyn ReleaseIdentifier> {
        if let Some(i) = self.state().identifier.clone() {
            return i;
        }
        let include = self.state().settings.identify.include_cached_airing;
        let id: Arc<dyn ReleaseIdentifier> =
            Arc::new(snap.identifier(self.inner.db.store(), include, self.today()));
        self.state().identifier = Some(id.clone());
        id
    }

    fn examine_data(&self, data: &FeedData) -> ExaminedFeed {
        let snap = self.store_snapshot();
        let (lang, available, user, s) = {
            let st = self.state();
            (
                st.config.title_language,
                st.available.clone(),
                st.config.username.clone(),
                st.settings.clone(),
            )
        };
        let lookup = snap.lookup(lang, &available);
        let ident = self.identifier(&snap);
        let filters = self.filters();
        let archive = self.archive_set();
        let ctx = ExamineContext {
            anime: &lookup,
            identifier: ident.as_ref(),
            filters: &filters,
            filters_enabled: s.filter.enabled,
            archive: &archive,
            debug_trace: s.filter.debug_trace,
            user: &user,
        };
        let mut items = examine(&data.items, &ctx);
        self.note_released_episodes(&items, &lookup);
        let marks = self.state().marks.clone();
        apply_marks(&mut items, &marks);
        ExaminedFeed {
            source_id: data.source_id.clone(),
            query: data.query.clone(),
            channel_title: data.channel_title.clone(),
            fetched_at: data.fetched_at,
            from_cache: data.from_cache,
            error: data.error.clone(),
            items,
        }
    }

    /// 7.6: raise the persisted "released up to episode N" hint of identified items.
    fn note_released_episodes(
        &self,
        items: &[crate::model::ExaminedItem],
        lookup: &dyn AnimeLookup,
    ) {
        let mut hints = self.released_episodes();
        let mut changed = false;
        for it in items {
            let Some(id) = it.media_id else { continue };
            let high = it.episode_range().1;
            let count = lookup
                .anime(id)
                .and_then(|a| a.episode_count)
                .filter(|c| *c > 0);
            if high == 0 || count.is_some_and(|c| high > c) {
                continue;
            }
            let e = hints.entry(id.0).or_insert(0);
            if high > *e {
                *e = high;
                changed = true;
            }
        }
        if changed && let Ok(json) = serde_json::to_string(&hints) {
            let _ = self.inner.db.store().kv_set(RELEASED_KEY, &json);
        }
    }

    fn released_episodes(&self) -> std::collections::BTreeMap<u32, u32> {
        self.inner
            .db
            .store()
            .kv_get(RELEASED_KEY)
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Highest episode of `id` seen released in a torrent feed (7.6, P2 hint).
    pub fn released_episode(&self, id: MediaId) -> Option<u32> {
        self.released_episodes().get(&id.0).copied()
    }

    /// Every released-episode hint (7.6); the app caches it for the airing estimates.
    pub fn released_episode_hints(&self) -> HashMap<MediaId, u32> {
        self.released_episodes()
            .into_iter()
            .map(|(id, ep)| (MediaId(id), ep))
            .collect()
    }

    fn show(&self, feed: ExaminedFeed) {
        self.state().feed = Arc::new(feed);
        self.emit(TorrentEvent::FeedChanged);
    }

    /// Re-examine the visible data without network (7.8).
    fn reexamine(&self) {
        let data = {
            let st = self.state();
            st.search.clone().or_else(|| st.latest.clone())
        };
        let data = match data {
            Some(d) => d,
            None => match self.cached_latest() {
                Some(d) => {
                    self.state().latest = Some(d.clone());
                    d
                }
                None => return,
            },
        };
        let feed = self.examine_data(&data);
        self.show(feed);
    }

    fn current_source(&self) -> Option<FeedSource> {
        let id = self.state().settings.discovery.source_id.clone();
        let sources = self.sources();
        sources
            .iter()
            .find(|s| s.id == id)
            .or_else(|| sources.iter().find(|s| s.enabled))
            .cloned()
    }

    fn trackers(&self) -> Vec<String> {
        self.state().settings.download.trackers.clone()
    }

    fn cached_latest(&self) -> Option<FeedData> {
        let source = self.current_source()?;
        let snap = self.inner.db.snapshot(&source.id, "").ok().flatten()?;
        Some(self.data_from_snapshot(&source, &snap, None))
    }

    fn data_from_snapshot(
        &self,
        source: &FeedSource,
        snap: &Snapshot,
        query: Option<String>,
    ) -> FeedData {
        let raw = crate::model::RawFeed {
            title: snap.channel_title.clone(),
            link: snap.channel_link.clone(),
            description: String::new(),
            items: snap.items.clone(),
        };
        FeedData {
            source_id: source.id.clone(),
            query,
            channel_title: snap.channel_title.clone(),
            items: extract_all(&raw, source, &source.latest_url, &self.trackers()),
            fetched_at: Some(snap.fetched_at),
            from_cache: true,
            error: None,
        }
    }

    // ---- fetching --------------------------------------------------------------------------

    /// Fetch `url` for `(source, query_key)`, storing the snapshot. On failure the cached
    /// snapshot (if any) is returned with the error text.
    async fn fetch_source(
        &self,
        source: &FeedSource,
        url: &str,
        query_key: &str,
        query: Option<String>,
    ) -> Result<FeedData, (String, Option<Box<FeedData>>)> {
        let snap = self.inner.db.snapshot(&source.id, query_key).ok().flatten();
        let now = self.now();
        let cached = |err: String| {
            let d = snap.as_ref().map(|s| FeedData {
                error: Some(err.clone()),
                ..self.data_from_snapshot(source, s, query.clone())
            });
            (err, d.map(Box::new))
        };
        let fetched = fetch_feed(
            self.inner.http.as_ref(),
            url,
            snap.as_ref().and_then(|s| s.etag.as_deref()),
            snap.as_ref().and_then(|s| s.last_modified.as_deref()),
        )
        .await;
        match fetched {
            Err(e) => Err(cached(e.message)),
            Ok(FeedFetch::NotModified) => match &snap {
                Some(s) => {
                    self.report(self.inner.db.touch_snapshot(&source.id, query_key, now));
                    Ok(FeedData {
                        fetched_at: Some(now),
                        from_cache: false,
                        ..self.data_from_snapshot(source, s, query.clone())
                    })
                }
                None => Err(cached(format!("{} returned no data.", url_host(url)))),
            },
            Ok(FeedFetch::Body {
                body,
                etag,
                last_modified,
                status,
            }) => {
                let raw = parse_rss(&body).map_err(|e| cached(feed_error_text(&e, url)))?;
                let snapshot = Snapshot {
                    source_id: source.id.clone(),
                    query_key: query_key.into(),
                    fetched_at: now,
                    http_status: Some(status),
                    etag,
                    last_modified,
                    channel_title: raw.title.clone(),
                    channel_link: raw.link.clone(),
                    items: raw.items.clone(),
                };
                self.report(self.inner.db.put_snapshot(&snapshot));
                Ok(FeedData {
                    source_id: source.id.clone(),
                    query,
                    channel_title: raw.title.clone(),
                    items: extract_all(&raw, source, url, &self.trackers()),
                    fetched_at: Some(now),
                    from_cache: false,
                    error: None,
                })
            }
        }
    }

    /// One feed check (6.5).
    async fn check_feed(&self, manual: bool) {
        let Some(source) = self.current_source() else {
            return;
        };
        let host = url_host(&source.latest_url);
        if manual {
            self.emit(TorrentEvent::Status(format!(
                "Checking new torrents via {host}..."
            )));
        }
        self.emit(TorrentEvent::CheckStarted {
            host: host.clone(),
            manual,
        });
        let result = self
            .fetch_source(&source, &source.latest_url, "", None)
            .await;
        let showing_search = self.state().search.is_some();
        match result {
            Ok(data) => {
                self.state().latest = Some(data.clone());
                let feed = self.examine_data(&data);
                let success = feed.marked().next().is_some();
                let message = if success {
                    "There are new torrents available!"
                } else {
                    "No new torrents found."
                };
                if !manual {
                    self.after_automatic_check(&feed).await;
                }
                if showing_search {
                    self.emit(TorrentEvent::NewResultsAvailable);
                } else {
                    self.show(feed);
                }
                self.emit(TorrentEvent::Status(message.into()));
                self.emit(TorrentEvent::CheckFinished {
                    ok: true,
                    message: message.into(),
                });
            }
            Err((message, cached)) => {
                if let Some(d) = cached {
                    self.state().latest = Some((*d).clone());
                    if !showing_search {
                        let feed = self.examine_data(&d);
                        self.show(feed);
                    }
                }
                self.emit(TorrentEvent::Status(message.clone()));
                self.emit(TorrentEvent::CheckFinished { ok: false, message });
            }
        }
    }

    /// Automatic check side effects: notify or download selected items (18.1, D-14).
    async fn after_automatic_check(&self, feed: &ExaminedFeed) {
        let s = self.settings_snapshot();
        let keys: Vec<String> = feed.marked().map(|i| i.item.key.clone()).collect();
        if keys.is_empty() {
            return;
        }
        match s.discovery.new_action {
            NewAction::Notify => {
                let fresh: HashSet<String> = self
                    .report(self.inner.db.notify_new(&keys, self.now()))
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                let items: Vec<_> = feed
                    .marked()
                    .filter(|i| fresh.contains(&i.item.key))
                    .collect();
                let lookup = self.anime_lookup();
                if let Some(n) = notify::new_torrents(&items, &lookup) {
                    self.emit(TorrentEvent::Notify(n));
                }
            }
            NewAction::Download => {
                let mut items: Vec<_> = feed.marked().collect();
                sort_for_download(&mut items, &s.download);
                self.enqueue_examined(&items, DownloadOrigin::FilterAuto);
            }
        }
    }

    async fn run_search(&self, title: String) {
        let s = self.settings_snapshot();
        let sources = self.sources();
        let source = sources
            .iter()
            .find(|x| x.id == s.discovery.search_source_id)
            .or_else(|| sources.first())
            .cloned();
        let Some(mut source) = source else { return };
        let template = if s.discovery.search_url_override.trim().is_empty() {
            source.search_url.clone().unwrap_or_default()
        } else {
            s.discovery.search_url_override.clone()
        };
        if !s.discovery.search_url_override.trim().is_empty() {
            source.kind = None;
        }
        let query_key = format!("q:{}", title.trim().to_lowercase());
        let result = if template.contains("%title%") {
            let url = search_url(&template, &title);
            self.fetch_source(&source, &url, &query_key, Some(title.clone()))
                .await
        } else {
            // No search URL (SubsPlease): filter the latest feed.
            let latest = self.state().latest.clone().or_else(|| self.cached_latest());
            match latest {
                Some(l) => Ok(FeedData {
                    query: Some(title.clone()),
                    items: crate::search::filter_latest(&l.items, &title),
                    ..l
                }),
                None => Err(("No feed to search.".to_string(), None)),
            }
        };
        let data = match result {
            Ok(d) => d,
            Err((msg, cached)) => {
                self.emit(TorrentEvent::Status(msg.clone()));
                cached.map(|d| *d).unwrap_or(FeedData {
                    source_id: source.id.clone(),
                    query: Some(title.clone()),
                    error: Some(msg),
                    ..Default::default()
                })
            }
        };
        self.state().search = Some(data.clone());
        let feed = self.examine_data(&data);
        let success = feed.marked().next().is_some();
        self.show(feed);
        self.emit(TorrentEvent::Status(
            if success {
                "There are new torrents available!"
            } else {
                "No new torrents found."
            }
            .into(),
        ));
    }

    // ---- smart search (12.3) ----------------------------------------------------------------

    /// Search torrents for an anime (the "Find torrents" drawer).
    pub async fn search_torrents(&self, req: SearchRequest) -> Result<SearchResponse, String> {
        let lookup = self.anime_lookup();
        let anime = lookup.anime(req.media_id).cloned().ok_or("Unknown anime")?;
        let offset = mapping_offset(self.inner.db.store(), req.media_id);
        let media = SearchMedia::from_view(&anime, offset);
        let sources = self.sources();
        let mut providers: Vec<FeedSource> = req
            .providers
            .iter()
            .filter_map(|id| sources.iter().find(|s| &s.id == id).cloned())
            .collect();
        if providers.is_empty() {
            let default = self.settings_snapshot().discovery.search_source_id;
            providers.extend(sources.iter().find(|s| s.id == default).cloned());
        }
        if providers.is_empty() {
            return Err("torrent provider not found".into());
        }
        let main = providers[0].id.clone();
        if req.smart
            && !provider_settings(&main, providers[0].search_url.is_some()).can_smart_search
        {
            return Err(format!("provider {main} does not support smart search"));
        }
        let key = format!(
            "{}|{}",
            providers
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>()
                .join(","),
            if req.smart {
                smart_cache_key(media.id, &req.options)
            } else {
                simple_cache_key(media.id, &req.options.query)
            }
        );
        let now = self.now();
        if !req.fresh
            && let Some((at, ttl, r)) = self.state().search_cache.get(&key).cloned()
            && now - at < ttl
        {
            return Ok(r);
        }
        let mut lists = Vec::new();
        let mut main_error = None;
        let mut raw_items: Vec<TorrentItem> = Vec::new();
        // The request actually run: a smart search that finds nothing is retried once as the
        // plain title search (issue #50).
        let mut run = req.clone();
        let mut broadened = false;
        loop {
            for (i, p) in providers.iter().enumerate() {
                match self.provider_search(p, &media, &run).await {
                    Ok(items) => {
                        raw_items.extend(items.iter().cloned());
                        lists.push(
                            items
                                .iter()
                                .map(ProviderTorrent::from_item)
                                .collect::<Vec<_>>(),
                        );
                    }
                    Err(e) if i == 0 => main_error = Some(e),
                    Err(_) => {}
                }
            }
            if run.smart && main_error.is_none() && lists.iter().all(Vec::is_empty) {
                run.smart = false;
                broadened = true;
                lists.clear();
                continue;
            }
            break;
        }
        // After a fallback the drawer shows the plain query that actually ran.
        let query = provider_query(&providers[0], &media, &run);
        let query_key = format!("s:{}", sha1_hex(key.as_bytes()));
        if let Some(e) = main_error {
            // Offline / failure: cached result regardless of TTL (D-29).
            if let Some(snap) = self.inner.db.snapshot(&main, &query_key).ok().flatten() {
                let items: Vec<TorrentItem> = snap
                    .items
                    .iter()
                    .filter_map(|r| serde_json::from_str::<TorrentItem>(&r.description).ok())
                    .collect();
                let torrents = self.previews(
                    items.iter().map(ProviderTorrent::from_item).collect(),
                    &media,
                    &anime,
                    &req,
                );
                return Ok(SearchResponse {
                    torrents,
                    stale: true,
                    fetched_at: snap.fetched_at,
                    query,
                    broadened: false,
                });
            }
            return Err(e);
        }
        let merged = merge_results(lists, &media);
        let torrents = self.previews(merged, &media, &anime, &run);
        let response = SearchResponse {
            torrents,
            stale: false,
            fetched_at: now,
            query,
            broadened,
        };
        let releasing = media.status == Some(AiringStatus::Releasing);
        // Keyed off the request, so a broadened result keeps the 1-minute TTL (12.3).
        let no_previews = req.smart && response.torrents.iter().all(|t| t.episode.is_none());
        let ttl = search_cache_ttl(response.torrents.is_empty(), no_previews, releasing);
        self.state()
            .search_cache
            .insert(key, (now, ttl, response.clone()));
        // Persist the items for offline use (stored as JSON in the raw description field).
        let snap = Snapshot {
            source_id: main,
            query_key,
            fetched_at: now,
            items: raw_items
                .iter()
                .map(|t| crate::model::RawItem {
                    title: t.title.clone(),
                    description: serde_json::to_string(t).unwrap_or_default(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        self.report(self.inner.db.put_snapshot(&snap));
        Ok(response)
    }

    fn previews(
        &self,
        torrents: Vec<ProviderTorrent>,
        media: &SearchMedia,
        anime: &crate::model::AnimeView,
        req: &SearchRequest,
    ) -> Vec<TorrentPreview> {
        let snap = self.store_snapshot();
        let ident = self.identifier(&snap);
        let wanted = req.options.episode_number;
        torrents
            .into_iter()
            .map(|mut t| {
                let parsed = crate::model::ParsedRelease::parse(&t.name);
                if let Some(i) = ident.identify(&parsed, &t.name)
                    && i.media_id == anime.id
                {
                    t.confirmed = wanted == 0 || i.episode.is_some_and(|e| e.1 == wanted);
                }
                if req.smart {
                    preview(t, media, wanted, media.absolute_season_offset > 0)
                } else {
                    TorrentPreview {
                        torrent: t,
                        episode: None,
                    }
                }
            })
            .collect()
    }

    async fn provider_search(
        &self,
        p: &FeedSource,
        media: &SearchMedia,
        req: &SearchRequest,
    ) -> Result<Vec<TorrentItem>, String> {
        let settings = provider_settings(&p.id, p.search_url.is_some());
        let mut urls = Vec::new();
        if req.smart && settings.can_smart_search {
            let (q, abs) = smart_query(media, &req.options, QuerySyntax::for_provider(&p.id));
            let mk = |q: &str| {
                if p.id == "nyaa" {
                    nyaa_url(q)
                } else {
                    animetosho_url(q)
                }
            };
            urls.push(mk(&q));
            if let Some(a) = abs {
                urls.push(mk(&a));
            }
        } else if let Some(t) = p.search_url.as_ref().filter(|t| t.contains("%title%")) {
            urls.push(search_url(t, &provider_query(p, media, req)));
        } else {
            let latest = self.fetch_latest_items(p).await?;
            let q = provider_query(p, media, req);
            return Ok(crate::search::filter_latest(&latest, &q));
        }
        let mut out = Vec::new();
        for (i, url) in urls.iter().enumerate() {
            if i > 0 && out.len() >= 3 {
                break;
            }
            out.extend(self.fetch_items(p, url).await?);
        }
        Ok(out)
    }

    async fn fetch_items(&self, p: &FeedSource, url: &str) -> Result<Vec<TorrentItem>, String> {
        match fetch_feed(self.inner.http.as_ref(), url, None, None)
            .await
            .map_err(|e| e.message)?
        {
            FeedFetch::Body { body, .. } => {
                let raw = parse_rss(&body).map_err(|e| feed_error_text(&e, url))?;
                Ok(extract_all(&raw, p, url, &self.trackers()))
            }
            FeedFetch::NotModified => Ok(Vec::new()),
        }
    }

    async fn fetch_latest_items(&self, p: &FeedSource) -> Result<Vec<TorrentItem>, String> {
        self.fetch_items(p, &p.latest_url).await
    }

    // ---- auto-downloader run (13.3) ----------------------------------------------------------

    async fn autodl_run(
        &self,
        simulation: bool,
        rule_ids: Option<Vec<i64>>,
    ) -> (RunSummary, Vec<SimulationResult>) {
        let s = self.settings_snapshot();
        let mut summary = RunSummary::default();
        let mut sim = Vec::new();
        if !s.autodl.enabled && !simulation {
            return (summary, sim);
        }
        let now = self.now();
        let mut rules: Vec<AutoDlRule> = self.rules().into_iter().filter(|r| r.enabled).collect();
        if let Some(ids) = &rule_ids {
            rules.retain(|r| ids.contains(&r.id));
        }
        let profiles = self.profiles();
        let items = self.autodl_items();
        let online = self.state().online;
        let mut actions = Vec::new();
        if !online {
            summary.message = "Auto-downloader waiting for connection".into();
        } else if !rules.is_empty() {
            let torrents = self.autodl_fetch(&rules, &profiles, &s).await;
            let existing = self.existing_hashes(&items, s.download.client).await;
            let lookup = self.anime_lookup();
            let offsets: HashMap<MediaId, u32> = rules
                .iter()
                .map(|r| {
                    (
                        r.media_id,
                        mapping_offset(self.inner.db.store(), r.media_id),
                    )
                })
                .collect();
            // #37: downloads still on their way count as handled, manual ones included.
            let downloading: Vec<(MediaId, u32, u32)> = self
                .downloads()
                .into_iter()
                .filter(|d| !matches!(d.state, DownloadState::Failed | DownloadState::Cancelled))
                .filter_map(|d| Some((d.media_id?, d.episode?.0, d.episode?.1)))
                .collect();
            actions = plan_run(&RunInput {
                rules: &rules,
                profiles: &profiles,
                torrents: &torrents,
                existing_hashes: &existing,
                lookup: &lookup,
                offsets: &offsets,
                items: &items,
                downloading: &downloading,
                strict_season_check: s.autodl.strict_season_check,
                now,
            });
        }
        let all_rules = self.rules();
        let delayed = plan_delayed(&items, &all_rules, now, &actions);
        actions.extend(delayed);
        for a in actions {
            self.execute(
                a,
                &all_rules,
                &items,
                simulation,
                &s,
                &mut summary,
                &mut sim,
            );
        }
        if !simulation {
            // D-39: retry queued items whose download failed earlier.
            if s.autodl.download_automatically && online {
                for i in self.autodl_items() {
                    if !i.downloaded
                        && !i.is_delayed
                        && !i.magnet.is_empty()
                        && all_rules.iter().any(|r| r.id == i.rule_id && r.enabled)
                        && !self
                            .downloads()
                            .iter()
                            .any(|d| d.autodl_item_id == Some(i.id) && d.state.is_active())
                    {
                        self.download_autodl_item(i.id);
                    }
                }
            }
            if s.autodl.notify
                && let Some(n) = notify::auto_downloader(
                    summary.downloaded + summary.queued,
                    s.autodl.download_automatically,
                )
            {
                self.emit(TorrentEvent::Notify(n));
            }
            self.emit(TorrentEvent::AutoDlChanged);
            self.emit(TorrentEvent::DownloadsChanged);
        }
        (summary, sim)
    }

    #[allow(clippy::too_many_arguments)]
    fn execute(
        &self,
        a: Action,
        rules: &[AutoDlRule],
        items: &[AutoDlItem],
        simulation: bool,
        s: &TorrentSettings,
        summary: &mut RunSummary,
        sim: &mut Vec<SimulationResult>,
    ) {
        let now = self.now();
        let to_item = |t: &NormalizedTorrent, base: AutoDlItem| AutoDlItem {
            link: t.item.link.clone(),
            hash: t.hash(),
            magnet: t
                .item
                .magnet
                .clone()
                .or_else(|| {
                    t.item
                        .info_hash
                        .as_ref()
                        .map(|h| format!("magnet:?xt=urn:btih:{h}"))
                })
                .unwrap_or_default(),
            torrent_name: t.item.title.clone(),
            torrent_json: serde_json::to_string(t).unwrap_or_default(),
            ..base
        };
        match a {
            Action::Delay {
                rule_id,
                media_id,
                episode,
                torrent,
                score,
                delay_until,
            } => {
                summary.delayed += 1;
                if simulation {
                    sim.push(sim_row(rule_id, media_id, episode, &torrent, score, true));
                    return;
                }
                let item = to_item(
                    &torrent,
                    AutoDlItem {
                        rule_id,
                        media_id,
                        episode,
                        is_delayed: true,
                        delay_until: Some(delay_until),
                        score,
                        ..Default::default()
                    },
                );
                self.report(self.inner.db.save_item(&item, now));
            }
            Action::Upgrade {
                item_id,
                torrent,
                score,
            } => {
                if simulation {
                    return;
                }
                if let Some(old) = items.iter().find(|i| i.id == item_id) {
                    let item = to_item(
                        &torrent,
                        AutoDlItem {
                            score,
                            ..old.clone()
                        },
                    );
                    self.report(self.inner.db.save_item(&item, now));
                }
            }
            Action::Download {
                rule_id,
                media_id,
                episode,
                torrent,
                score,
                item_id,
            } => {
                // Re-check: a non-delayed item for this episode may exist by now.
                let current = self.autodl_items();
                if current.iter().any(|i| {
                    i.media_id == media_id
                        && i.episode == episode
                        && !i.is_delayed
                        && Some(i.id) != item_id
                }) {
                    return;
                }
                if simulation {
                    sim.push(sim_row(rule_id, media_id, episode, &torrent, score, false));
                    if s.autodl.download_automatically {
                        summary.downloaded += 1
                    } else {
                        summary.queued += 1
                    }
                    return;
                }
                let base = item_id
                    .and_then(|id| current.iter().find(|i| i.id == id).cloned())
                    .unwrap_or(AutoDlItem {
                        rule_id,
                        media_id,
                        episode,
                        ..Default::default()
                    });
                let mut item = to_item(
                    &torrent,
                    AutoDlItem {
                        score,
                        is_delayed: false,
                        delay_until: None,
                        downloaded: s.autodl.download_automatically,
                        ..base
                    },
                );
                let Some(id) = self.report(self.inner.db.save_item(&item, now)) else {
                    return;
                };
                item.id = id;
                if s.autodl.download_automatically {
                    let dest = rules
                        .iter()
                        .find(|r| r.id == rule_id)
                        .map(|r| r.destination.clone());
                    self.enqueue_rule_download(&torrent.item, &item, dest);
                    summary.downloaded += 1;
                } else {
                    summary.queued += 1;
                }
            }
        }
    }

    /// 13.4: latest feeds plus group/resolution searches of every provider in use.
    async fn autodl_fetch(
        &self,
        rules: &[AutoDlRule],
        profiles: &[AutoDlProfile],
        s: &TorrentSettings,
    ) -> Vec<NormalizedTorrent> {
        let sources = self.sources();
        let mut ids: Vec<String> = s.autodl.sources.clone();
        for r in rules {
            ids.extend(r.providers.iter().cloned());
            for p in crate::autodl::rule_profiles(r, profiles) {
                ids.extend(p.providers.iter().cloned());
            }
        }
        let mut seen = HashSet::new();
        ids.retain(|i| seen.insert(i.clone()));
        let default = ids.first().cloned().unwrap_or_default();
        let mut pool: Vec<TorrentItem> = Vec::new();
        for id in ids {
            let Some(src) = sources.iter().find(|x| x.id == id) else {
                continue;
            };
            match self.fetch_latest_items(src).await {
                Ok(items) => pool.extend(items),
                Err(e) => tracing::warn!("auto-downloader: {id}: {e}"),
            }
            let relevant: Vec<&AutoDlRule> = rules
                .iter()
                .filter(|r| {
                    if !r.providers.is_empty() {
                        return r.providers.contains(&id);
                    }
                    let ps = crate::autodl::rule_profiles(r, profiles);
                    let pp: Vec<&String> = ps.iter().flat_map(|p| p.providers.iter()).collect();
                    if !pp.is_empty() {
                        pp.contains(&&id)
                    } else {
                        id == default
                    }
                })
                .collect();
            let Some(template) = src.search_url.clone().filter(|t| t.contains("%title%")) else {
                continue;
            };
            for (group, resolutions) in release_group_to_resolutions(&relevant, profiles) {
                let mut found = false;
                for r in resolutions.iter().take(2) {
                    if r == "-" {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    if let Ok(items) = self
                        .fetch_items(src, &search_url(&template, &format!("{group} {r}")))
                        .await
                    {
                        found |= !items.is_empty();
                        pool.extend(items);
                    }
                }
                if !found {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    if let Ok(items) = self.fetch_items(src, &search_url(&template, &group)).await {
                        pool.extend(items);
                    }
                }
            }
        }
        let mut hashes = HashSet::new();
        pool.into_iter()
            .filter(|t| t.info_hash.is_some())
            .filter(|t| hashes.insert(t.info_hash.clone().unwrap_or_default().to_ascii_lowercase()))
            .map(NormalizedTorrent::new)
            .collect()
    }

    async fn existing_hashes(&self, items: &[AutoDlItem], kind: ClientKind) -> HashSet<String> {
        let mut set: HashSet<String> = self.archive_set().hashes;
        set.extend(
            self.inner
                .db
                .handed_off_hashes()
                .unwrap_or_default()
                .into_iter()
                .map(|h| h.to_ascii_lowercase()),
        );
        set.extend(
            items
                .iter()
                .filter(|i| !i.is_delayed && !i.hash.is_empty())
                .map(|i| i.hash.to_ascii_lowercase()),
        );
        if let Some(c) = self.client_for(kind) {
            match c.list().await {
                Ok(list) => set.extend(list.into_iter().map(|t| t.hash)),
                Err(e) => tracing::warn!("auto-downloader: could not list client torrents: {e}"),
            }
        }
        set
    }

    // ---- download queue (14) ------------------------------------------------------------------

    async fn process_downloads(&self) {
        loop {
            if self.state().shutdown {
                return;
            }
            let now = self.now();
            let Some(mut job) = self.inner.db.next_download(now).ok().flatten() else {
                return;
            };
            job.state = DownloadState::Fetching;
            self.report(self.inner.db.update_download(&job, now));
            self.emit(TorrentEvent::DownloadsChanged);
            let result = self.run_job(&mut job).await;
            let now = self.now();
            match result {
                Ok(message) => {
                    job.state = DownloadState::HandedOff;
                    job.last_error = None;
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
                        None => {
                            job.state = DownloadState::Failed;
                            if let Some(item_id) = job.autodl_item_id
                                && let Some(mut item) =
                                    self.autodl_items().into_iter().find(|i| i.id == item_id)
                            {
                                item.downloaded = false;
                                self.report(self.inner.db.save_item(&item, now));
                                self.emit(TorrentEvent::AutoDlChanged);
                            }
                        }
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

    fn on_handed_off(&self, job: &DownloadRequest) {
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

    async fn run_job(&self, job: &mut DownloadRequest) -> Result<String, JobError> {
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
                Ok(if magnet {
                    "Found magnet link for the torrent file."
                } else {
                    "Successfully downloaded the torrent file."
                }
                .into())
            }
            kind => {
                let client = self
                    .client_for(kind)
                    .ok_or_else(|| JobError::Permanent("no client".into()))?;
                self.ensure_running(kind, client.as_ref()).await?;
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
                if let (Some(sel), AddOutcome::Added) = (&job.file_selection, &outcome)
                    && let Some(hash) = job
                        .info_hash
                        .clone()
                        .or_else(|| job.magnet.as_deref().and_then(extract_info_hash))
                {
                    self.select_files(client.as_ref(), &hash, sel, job.media_id)
                        .await?;
                }
                Ok("Successfully added the torrent to the client.".into())
            }
        }
    }

    /// Start the client executable when configured and unreachable (15.1 "Start").
    async fn ensure_running(
        &self,
        kind: ClientKind,
        client: &dyn ClientBackend,
    ) -> Result<(), JobError> {
        // The client's own "could not connect" text says how to fix it (#35).
        let unreachable = match client.test().await {
            Ok(_) => return Ok(()),
            Err(ClientError::Auth) => {
                return Err(JobError::Permanent("invalid username or password".into()));
            }
            Err(ClientError::Unreachable(m)) => Some(m),
            Err(_) => None,
        };
        let path = {
            let st = self.state();
            match kind {
                ClientKind::QBittorrent => st.settings.clients.qbittorrent.path.clone(),
                ClientKind::Transmission => st.settings.clients.transmission.path.clone(),
                ClientKind::External => String::new(),
            }
        };
        let offline = |this: &Self| {
            let first = {
                let mut st = this.state();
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
        let _ = self.inner.launcher.spawn(path.trim(), &[], false);
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if client.test().await.is_ok() {
                self.state().client_offline_notified = false;
                return Ok(());
            }
        }
        Err(offline(self))
    }

    /// Smart select / deselect (14.8). Failures remove the torrent (D-40: keep data).
    async fn select_files(
        &self,
        client: &dyn ClientBackend,
        hash: &str,
        sel: &FileSelection,
        media: Option<MediaId>,
    ) -> Result<(), JobError> {
        let fail = |e: String| JobError::Permanent(e);
        let mut files = Vec::new();
        for _ in 0..120 {
            files = client.files(hash.to_string()).await.unwrap_or_default();
            if !files.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let remove = || client.remove(vec![hash.to_string()], false);
        if files.is_empty() {
            let _ = remove().await;
            return Err(fail("Unable to retrieve torrent files (timeout)".into()));
        }
        if client.pause(vec![hash.to_string()]).await.is_err() {
            let _ = remove().await;
            return Err(fail("could not pause the torrent".into()));
        }
        let unwanted = match sel {
            FileSelection::Deselect(i) => Ok(i.clone()),
            FileSelection::Episodes(eps) => {
                let (media, data) = analyzer_media(self.inner.db.store(), media);
                smart_select(&files, eps, &media, &data)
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
    async fn fetch_torrent_file(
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

    // ---- the loop (17) -------------------------------------------------------------------------

    /// Background loop: feed auto-check, auto-downloader, delayed items, download queue. Sleeps
    /// until the next deadline or a command.
    pub async fn run(&self) {
        self.startup();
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
        if !s.filter.filters_initialized {
            if self.filters().is_empty() {
                self.report(self.inner.db.replace_filters(&filter::default_filters()));
            }
            s.filter.filters_initialized = true;
            self.report(self.inner.db.save_settings(&s));
            self.state().settings = s.clone();
        }
        self.report(self.inner.db.prune_downloads(self.now()));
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
        st.next_autodl = s.autodl.enabled.then_some(now + STARTUP_AUTODL_DELAY);
        st.pending.reexamine = true;
    }

    fn next_wake(&self) -> Option<i64> {
        let (feed, autodl) = {
            let st = self.state();
            let feed = if st.online { st.next_feed_check } else { None };
            (feed, st.next_autodl)
        };
        let delay = crate::autodl::next_delay_due(&self.autodl_items()).map(|d| d + 1);
        let download = self.inner.db.next_download_due().ok().flatten();
        [feed, autodl, delay, download].into_iter().flatten().min()
    }

    /// Everything due now.
    pub async fn tick(&self) {
        let (search, manual, reexamine, autodl_now) = {
            let mut st = self.state();
            let manual = std::mem::take(&mut st.pending.manual_check);
            // Marked together with the take, so a press while a feed search runs first
            // coalesces into this check too (2.3).
            st.manual_running |= manual;
            (
                st.pending.search.take(),
                manual,
                std::mem::take(&mut st.pending.reexamine),
                std::mem::take(&mut st.pending.autodl),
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
                    message: "Automatic check interrupted.".into(),
                });
            }
            // A pending manual check replaces the interrupted one; after a search the automatic
            // check stays due and runs on the next pass.
            if done || self.state().pending.manual_check {
                self.state().next_feed_check =
                    Some(self.now() + i64::from(s.discovery.check_interval_min) * 60);
            }
        }
        let autodl_due = self.state().next_autodl.is_some_and(|t| t <= now);
        if s.autodl.enabled && (autodl_due || autodl_now) {
            self.emit(TorrentEvent::AutoDlRunStarted);
            match self.preemptable(self.autodl_run(false, None)).await {
                Some((summary, _)) => {
                    self.emit(TorrentEvent::AutoDlRunFinished(summary));
                    self.state().next_autodl =
                        Some(self.now() + i64::from(s.autodl.interval_min) * 60);
                }
                None => {
                    // Interrupted while fetching (nothing written yet): run again after the
                    // user's check or search.
                    self.emit(TorrentEvent::AutoDlRunFinished(RunSummary {
                        message: AUTODL_INTERRUPTED.into(),
                        ..Default::default()
                    }));
                    self.state().next_autodl = Some(self.now());
                }
            }
        } else if crate::autodl::next_delay_due(&self.autodl_items()).is_some_and(|d| d < now) {
            // D-34: delayed items wake at their due time (no fetch).
            let items = self.autodl_items();
            let rules = self.rules();
            let mut summary = RunSummary::default();
            let mut sim = Vec::new();
            for a in plan_delayed(&items, &rules, now, &[]) {
                self.execute(a, &rules, &items, false, &s, &mut summary, &mut sim);
            }
            self.emit(TorrentEvent::AutoDlChanged);
        }
        self.process_downloads().await;
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;

fn sim_row(
    rule_id: i64,
    media_id: MediaId,
    episode: u32,
    t: &NormalizedTorrent,
    score: i32,
    is_delayed: bool,
) -> SimulationResult {
    SimulationResult {
        rule_id,
        media_id,
        episode,
        link: t.item.link.clone(),
        hash: t.hash(),
        torrent_name: t.item.title.clone(),
        score,
        source_id: t.source_id.clone(),
        is_delayed,
    }
}

fn archive_entry(
    item: &TorrentItem,
    media: Option<MediaId>,
    episode: Option<(u32, u32)>,
    reason: &str,
    now: i64,
) -> ArchiveEntry {
    ArchiveEntry {
        id: 0,
        title: item.title.clone(),
        info_hash: item.info_hash.clone(),
        media_id: media,
        episode: episode.map(|e| e.1),
        source_id: Some(item.source_id.clone()).filter(|s| !s.is_empty()),
        reason: reason.into(),
        created_at: now,
    }
}

fn feed_error_text(e: &FeedError, url: &str) -> String {
    match e {
        FeedError::HtmlResponse | FeedError::NotRss => {
            format!("{} did not return a valid RSS feed.", url_host(url))
        }
    }
}

fn client_job_error(e: ClientError) -> JobError {
    match e {
        ClientError::Unreachable(m) | ClientError::Other(m) => JobError::Transient(m),
        ClientError::Auth => JobError::Permanent("invalid username or password".into()),
        ClientError::Rejected(m) => JobError::Permanent(m),
    }
}
