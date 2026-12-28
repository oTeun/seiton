//! Torrent wiring (TOR-01..15): starts `seiton-torrent`'s service loop on tokio, pumps its
//! events into [`AppState`], keeps the UI caches the Torrents pages read, routes
//! notifications, mirrors library availability and stores client passwords in the OS
//! keyring.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{App, Context, Entity};
use seiton_core::{AnimeId, TitleLanguage};
use seiton_torrent::clients::{ClientError, ClientTorrent};
use seiton_torrent::download::{DownloadRequest, DownloadState};
use seiton_torrent::follow::Show;
use seiton_torrent::repo::RulesNotice;
use seiton_torrent::{
    ClientSecrets, FeedSource, NotificationKind, ServiceConfig, TorrentEvent, TorrentService,
    TorrentSettings,
};

use crate::episode_downloads::transfer;
use crate::nav::Page;
use crate::state::{AppState, OrLog};

/// Keyring account names for the client passwords (never written to disk in plain text).
pub const QBT_SECRET: &str = "qbittorrent-password";
pub const TRANSMISSION_SECRET: &str = "transmission-password";
/// The password of the built-in client's own proxy; the app's is `services::PROXY_SECRET`.
pub const BUILTIN_PROXY_SECRET: &str = "torrent-proxy";

/// Notification action id that opens the Torrents page.
pub const NOTIFY_ACTION: &str = "torrents:new";
/// Notification action id of "Start qBittorrent" (#285).
pub const START_CLIENT_ACTION: &str = "torrents:start-client";

/// The torrent service's launcher with the client lookup from `seiton-platform` (#285,
/// TOR-13): `seiton-torrent` does not depend on the OS crate.
pub struct AppLauncher;

impl seiton_torrent::Launcher for AppLauncher {
    fn open(&self, target: &str) -> std::io::Result<()> {
        seiton_torrent::SystemLauncher.open(target)
    }

    fn spawn(&self, program: &str, args: &[String], hidden: bool) -> std::io::Result<()> {
        seiton_torrent::SystemLauncher.spawn(program, args, hidden)
    }

    fn find_client(&self, kind: seiton_torrent::ClientKind) -> Option<PathBuf> {
        use seiton_platform::torrent_client::{TorrentClient, find};
        match kind {
            seiton_torrent::ClientKind::QBittorrent => find(TorrentClient::QBittorrent),
            seiton_torrent::ClientKind::Transmission => find(TorrentClient::Transmission),
            seiton_torrent::ClientKind::Builtin | seiton_torrent::ClientKind::External => None,
        }
    }
}

/// Service configuration from the app settings.
pub fn service_config(
    data_dir: &std::path::Path,
    title_language: TitleLanguage,
    show_adult: bool,
    username: &str,
) -> ServiceConfig {
    ServiceConfig {
        data_dir: data_dir.to_path_buf(),
        default_folder: seiton_store::DataDirs::downloads_folder(),
        title_language,
        show_adult,
        username: username.to_string(),
        utc_offset_secs: chrono::Local::now().offset().local_minus_utc(),
    }
}

/// Client passwords from the keyring (missing or unreadable = empty).
pub fn load_secrets(settings: &TorrentSettings) -> ClientSecrets {
    let read = |k: &str| {
        seiton_platform::secrets::load_secret(k)
            .map_err(|e| tracing::warn!("could not read {k} from the keyring: {e}"))
            .ok()
            .flatten()
            .unwrap_or_default()
    };
    ClientSecrets {
        qbittorrent_password: read(QBT_SECRET),
        transmission_password: read(TRANSMISSION_SECRET),
        // No username, so no password is used: leave the keyring alone.
        builtin_proxy_password: if settings.clients.builtin.proxy.username.is_empty() {
            String::new()
        } else {
            read(BUILTIN_PROXY_SECRET)
        },
    }
}

/// The jobs' channel. Both of its ends live in [`TorrentRuntime`]: `start` takes a copy of the
/// receiver, and anything sent before that waits for it.
struct Jobs {
    tx: async_channel::Sender<TorrentJob>,
    rx: async_channel::Receiver<TorrentJob>,
}

impl Default for Jobs {
    fn default() -> Self {
        let (tx, rx) = async_channel::unbounded();
        Jobs { tx, rx }
    }
}

type TorrentJob = Box<dyn FnOnce(&TorrentService) + Send>;

/// UI caches of the torrent service, refreshed on its events.
#[derive(Default)]
pub struct TorrentRuntime {
    pub downloads: Vec<DownloadRequest>,
    pub sources: Vec<FeedSource>,
    pub settings: TorrentSettings,
    /// The one-time notice after the auto-downloader's rules became Torrent preferences.
    pub rules_notice: Option<RulesNotice>,
    /// What shows have of their own for automatic downloads (#438).
    pub shows: HashMap<AnimeId, Show>,
    /// Episodes that are out, but only in releases that do not fit: the user has to choose.
    pub choices: HashSet<(AnimeId, u32)>,
    /// Episodes where a manual download click found no sure release ("No match" / "Pick").
    pub no_match: HashSet<(AnimeId, u32)>,
    /// Episodes Seiton is currently following by itself (window open, no pick needed, online),
    /// as `(media_id, first_episode, last_episode)`.
    pub followed: HashSet<(AnimeId, u32, u32)>,
    /// Automatic search request currently in flight.
    pub auto_searching: Option<(AnimeId, u32, u32)>,
    /// Episode ranges a click is looking for a release for.
    pub searching: HashSet<(AnimeId, u32, u32)>,
    /// The selected client is being asked for its transfers.
    pub polling: bool,
    /// Downloads waiting for a closed API client, or for one being started (#285).
    pub client_wait: Option<seiton_torrent::ClientWait>,
    /// All API clients that currently have waiting downloads.
    pub client_waits: Vec<seiton_torrent::ClientWait>,
    /// What the selected API client said last about its transfers (15.4), `None` until it did.
    pub transfers: Option<Vec<ClientTorrent>>,
    /// Why it does not answer now.
    pub out_of_reach: Option<ClientError>,
    /// Transfers of the built-in client, which sends them when they change. Kept whichever
    /// client is selected: they go on after a switch.
    pub builtin_transfers: Vec<ClientTorrent>,
    /// Why the built-in client does not run, while it has something to do.
    pub builtin_error: Option<String>,
    /// Completed qBittorrent/Transmission transfers already processed for direct library import.
    pub completed_transfers: HashSet<(seiton_torrent::ClientKind, String)>,
    /// Released-episode hints (TORRENTS 7.6): highest episode a search found per
    /// anime, raising the list's airing estimate (LIST-11).
    pub released: HashMap<AnimeId, u32>,
    /// Bumped whenever a cache changes.
    pub version: u64,
    /// Service calls too slow for the UI thread, run one after another (#254).
    jobs: Jobs,
}

impl TorrentRuntime {
    /// Whether an episode has no sure release and needs the user to pick one (either from
    /// automatic search patience or from clicking Download).
    pub fn needs_pick(&self, id: AnimeId, ep: u32) -> bool {
        self.choices.contains(&(id, ep)) || self.no_match.contains(&(id, ep))
    }

    /// Whether Seiton is currently following `first..=last` of `id` by itself (window open,
    /// no pick needed, online).
    pub fn is_followed(&self, id: AnimeId, first: u32, last: u32) -> bool {
        self.followed
            .iter()
            .any(|&(fid, lo, hi)| fid == id && lo <= first && hi >= last)
    }

    /// Whether an HTTP search request (click or automatic) is running right now for
    /// `first..=last` of `id`.
    pub fn is_searching_now(&self, id: AnimeId, first: u32, last: u32) -> bool {
        self.searching
            .iter()
            .chain(self.auto_searching.iter())
            .any(|&(sid, lo, hi)| sid == id && lo <= first && hi >= last)
    }

    fn transfer_of(&self, d: &DownloadRequest) -> Option<&ClientTorrent> {
        let hash = d.effective_hash()?;
        let list: &[ClientTorrent] = match d.client {
            seiton_torrent::ClientKind::Builtin => &self.builtin_transfers,
            kind if kind == self.settings.download.client => self.transfers.as_deref()?,
            _ => return None,
        };
        list.iter().find(|t| t.hash.eq_ignore_ascii_case(&hash))
    }

    /// Episodes whose newest non-cancelled download failed (in the queue or in the client).
    pub fn failed_episodes(&self) -> HashSet<(AnimeId, u32)> {
        let mut newest: HashMap<(AnimeId, u32), (i64, bool)> = HashMap::new();
        for d in &self.downloads {
            if d.state == DownloadState::Cancelled {
                continue;
            }
            let Some(id) = d.media_id else {
                continue;
            };
            let failed = d.state == DownloadState::Failed
                || (d.state == DownloadState::HandedOff
                    && self.transfer_of(d).is_some_and(|t| t.error.is_some()));
            for ep in d.episodes_list() {
                let job = (d.id, failed);
                let known = newest.entry((id, ep)).or_insert(job);
                *known = job.max(*known);
            }
        }
        let failed = newest.into_iter().filter(|(_, (_, failed))| *failed);
        failed.map(|(key, _)| key).collect()
    }
}

/// For a queue that starts on a button (#285).
pub fn queued_text(n: usize) -> String {
    let (torrents, them) = match n {
        1 => ("1 torrent".to_string(), "it"),
        n => (format!("{n} torrents"), "them"),
    };
    format!("Added {torrents} to queue \u{2014} start {them} in Torrents")
}

impl AppState {
    /// Title language and user for `%user%`, from the settings and the account.
    pub fn torrent_config(&self) -> ServiceConfig {
        let user = self.viewer.as_ref().map_or_else(
            || self.settings.account.username.clone(),
            |v| v.name.clone(),
        );
        service_config(
            self.services.dirs.root(),
            self.title_language(),
            self.settings.content.show_adult,
            &user,
        )
    }

    /// The list or titles changed: identify releases anew.
    pub fn torrent_list_changed(&mut self) {
        self.services.torrents.list_changed();
    }

    /// Run a service call that reads the store off the UI thread, in the order of these calls.
    /// The receiver gets its result and may be dropped.
    pub fn torrent_job<T: Send + 'static>(
        &self,
        job: impl FnOnce(&TorrentService) -> T + Send + 'static,
    ) -> async_channel::Receiver<T> {
        let (tx, rx) = async_channel::bounded(1);
        let job: TorrentJob = Box::new(move |svc| {
            let _ = tx.try_send(job(svc));
        });
        let _ = self.torrent.jobs.tx.try_send(job);
        rx
    }

    /// Re-read every cache from the service.
    pub fn refresh_torrents(&mut self) {
        let svc = self.services.torrents.clone();
        self.torrent.settings = svc.settings();
        self.torrent.downloads = svc.downloads();
        self.torrent.client_waits = svc.client_waits();
        self.torrent.client_wait = self.torrent.client_waits.first().cloned();
        self.torrent.rules_notice = svc.rules_notice();
        self.torrent.sources = svc.sources();
        self.torrent.builtin_transfers = svc.builtin_transfers().or_log("the transfers");
        self.torrent.builtin_error = svc.builtin_error();
        self.torrent.version += 1;
    }

    pub fn refresh_torrent_settings(&mut self) {
        let client = self.torrent.settings.download.client;
        self.torrent.settings = self.services.torrents.settings();
        if self.torrent.settings.download.client != client {
            // Another client's list.
            self.torrent.transfers = None;
            self.torrent.out_of_reach = None;
        }
        self.torrent.sources = self.services.torrents.sources();
        self.torrent.rules_notice = self.services.torrents.rules_notice();
        self.torrent.version += 1;
    }

    /// Save torrent settings (validated by the service) and refresh the cache.
    pub fn update_torrent_settings(&mut self, f: impl FnOnce(&mut TorrentSettings)) {
        let mut s = self.services.torrents.settings();
        let before = s.clone();
        f(&mut s);
        if s != before {
            self.services.torrents.set_settings(s);
            self.refresh_torrent_settings();
        }
    }

    /// Downloads that need the user, for the sidebar: failed or on hold.
    pub fn stuck_downloads(&self) -> usize {
        let t = &self.torrent;
        let stuck = |d: &&DownloadRequest| match d.state {
            DownloadState::Failed | DownloadState::Held => true,
            s if s.is_active() => false,
            DownloadState::Cancelled => false,
            _ => transfer(d, &|c| self.transfers_of(c)).is_some_and(|t| t.error.is_some()),
        };
        t.downloads.iter().filter(stuck).count()
    }

    /// "Start qBittorrent" (#285) from the Torrents page or the notification. Flashes what
    /// happened; `false` when it could not start.
    pub fn start_torrent_client(&mut self, kind: seiton_torrent::ClientKind) -> bool {
        let svc = self.services.torrents.clone();
        let started = match svc.start_client(kind) {
            Ok(()) => {
                self.flash(format!("Starting {}\u{2026}", kind.label()), false);
                true
            }
            Err(e) => {
                self.flash(e, true);
                false
            }
        };
        self.torrent.client_waits = svc.client_waits();
        self.torrent.client_wait = self.torrent.client_waits.first().cloned();
        self.torrent.version += 1;
        started
    }

    pub fn on_torrent_event(&mut self, ev: TorrentEvent, cx: &mut Context<Self>) {
        let svc = self.services.torrents.clone();
        match ev {
            // The app's notification switch covers every torrent notification.
            TorrentEvent::Notify(_) if !self.settings.notifications.torrents => {}
            TorrentEvent::Notify(n) => match n.kind {
                NotificationKind::NewEpisodes => seiton_platform::shell::notify_with_action(
                    &n.title,
                    &n.body,
                    "Show",
                    NOTIFY_ACTION,
                ),
                // #285: "Start qBittorrent" when Seiton knows where it is.
                NotificationKind::ClientOffline => {
                    match svc.client_wait().filter(|w| w.can_start) {
                        Some(w) => seiton_platform::shell::notify_with_action(
                            &n.title,
                            &n.body,
                            &format!("Start {}", w.client.label()),
                            START_CLIENT_ACTION,
                        ),
                        None => seiton_platform::shell::notify(&n.title, &n.body),
                    }
                }
                NotificationKind::DownloadError | NotificationKind::DownloadDone => {
                    seiton_platform::shell::notify(&n.title, &n.body)
                }
            },
            TorrentEvent::DownloadsChanged => {
                self.torrent.downloads = svc.downloads();
                self.torrent.client_waits = svc.client_waits();
                self.torrent.client_wait = self.torrent.client_waits.first().cloned();
                // Also what a waiting download says of it.
                self.torrent.builtin_error = svc.builtin_error();
            }
            TorrentEvent::ClientWaitChanged => {
                self.torrent.client_waits = svc.client_waits();
                self.torrent.client_wait = self.torrent.client_waits.first().cloned();
                self.torrent.builtin_error = svc.builtin_error();
            }
            TorrentEvent::DownloadFinished {
                ok,
                message,
                add_to_list,
                ..
            } => {
                self.torrent.downloads = svc.downloads();
                self.torrent.client_waits = svc.client_waits();
                self.torrent.client_wait = self.torrent.client_waits.first().cloned();
                // 14.6: "Add to my list (Planning)" applies after a successful download; the
                // job carries the choice, so it survives a restart (#8).
                if let Some(id) = add_to_list
                    && self.is_unlisted(id)
                    && let Some(anime) = self.services.store.get_anime(id).or_log("the anime")
                {
                    self.add_to_list(&anime, seiton_core::ListStatus::Planning, cx);
                }
                if !ok {
                    self.flash(message, true);
                }
            }
            TorrentEvent::SettingsChanged => self.refresh_torrent_settings(),
            TorrentEvent::AutomaticChanged => {
                self.refresh_automatic(cx);
                return;
            }
            TorrentEvent::Transfers(list) => {
                self.torrent.builtin_transfers = list;
                if self.torrent.downloads.iter().any(|d| {
                    d.client == seiton_torrent::ClientKind::Builtin
                        && d.state == DownloadState::HandedOff
                        && d.media_id.is_some()
                        && !d.has_known_episodes()
                }) {
                    let _ = self.torrent_job(|svc| svc.resolve_builtin_unknown_episodes());
                }
                if !matches!(
                    self.page(),
                    Page::Torrents | Page::Schedule | Page::Anime(_)
                ) {
                    return;
                }
            }
            // Put completed video files straight into the library (also when watch_folders is off).
            TorrentEvent::FilesCompleted(completed) => {
                self.torrent.downloads = svc.downloads();
                let job = self
                    .torrent
                    .downloads
                    .iter()
                    .filter(|d| {
                        d.client == seiton_torrent::ClientKind::Builtin
                            && d.state != DownloadState::Cancelled
                            && d.effective_hash()
                                .is_some_and(|h| h.eq_ignore_ascii_case(&completed.hash))
                    })
                    .max_by_key(|d| d.id)
                    .cloned();
                let media_id = job.as_ref().and_then(|j| j.media_id).or(completed.media_id);
                if let Some(id) = media_id {
                    let episodes = job
                        .as_ref()
                        .map(DownloadRequest::episodes_list)
                        .unwrap_or_default();
                    let dest = job.as_ref().and_then(|j| j.destination.clone());
                    let single = completed.files.len() == 1 && episodes.len() == 1;
                    self.register_completed_download(
                        id,
                        episodes,
                        completed.files,
                        dest,
                        single,
                        cx,
                    );
                } else {
                    let roots = &self.settings.library.folders;
                    if completed
                        .files
                        .iter()
                        .any(|p| seiton_library::is_inside_library(p, roots))
                    {
                        self.scan_library(false, false, cx);
                    }
                }
            }
            TorrentEvent::AnimeFolderSet(id) => {
                self.reload_rows(&[id]);
            }
            TorrentEvent::Error(e) => {
                tracing::warn!("torrents: {e}");
                self.flash(e, true);
            }
        }
        self.torrent.version += 1;
        cx.notify();
    }
}

/// Start the service loop, the event pump and the library mirror.
pub fn start(
    state: &Entity<AppState>,
    events: async_channel::Receiver<TorrentEvent>,
    runtime: &tokio::runtime::Handle,
    cx: &mut App,
) {
    let svc = state.read(cx).services.torrents.clone();
    runtime.spawn({
        let svc = svc.clone();
        async move { svc.run().await }
    });
    // Cheap reads only at startup; the pages refresh everything when they open.
    state.update(cx, |s, cx| {
        s.torrent.settings = svc.settings();
        s.torrent.downloads = svc.downloads();
        s.torrent.client_waits = svc.client_waits();
        s.torrent.client_wait = s.torrent.client_waits.first().cloned();
        s.torrent.released = svc.released_episode_hints();
        s.refresh_automatic(cx);
    });

    let jobs = state.read(cx).torrent.jobs.rx.clone();
    runtime.spawn(async move {
        while let Ok(job) = jobs.recv().await {
            let svc = svc.clone();
            if let Err(e) = tokio::task::spawn_blocking(move || job(&svc)).await {
                tracing::error!("torrent job: {e}");
            }
        }
    });

    let weak = state.downgrade();
    cx.spawn(async move |cx| {
        while let Ok(ev) = events.recv().await {
            if weak.update(cx, |s, cx| s.on_torrent_event(ev, cx)).is_err() {
                break;
            }
        }
    })
    .detach();

    // The library follows the index: availability (7.2 LocalEpisodeAvailable, automatic
    // downloads), each anime's folder and the library folders (download destination, #172).
    let mut seen: Option<(Option<usize>, Vec<PathBuf>)> = None;
    cx.observe(state, move |state, cx| {
        let s = state.read(cx);
        let key = (
            s.library().map(|l| Arc::as_ptr(l) as usize),
            s.settings.library.folders.clone(),
        );
        if seen.as_ref() == Some(&key) {
            return;
        }
        let mut library = seiton_torrent::LibraryInfo {
            roots: key.1.clone(),
            ..Default::default()
        };
        if let Some(l) = s.library() {
            library.available = l.owned();
            library.folders = l.folders();
        }
        seen = Some(key);
        s.services.torrents.set_library(library);
    })
    .detach();
}
