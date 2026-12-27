//! Torrent wiring (TOR-01..15): starts `seiton-torrent`'s service loop on tokio, pumps its
//! events into [`AppState`], keeps the UI caches the Torrents pages read, routes
//! notifications, mirrors library availability and stores client passwords in the OS
//! keyring.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{App, Context, Entity};
use seiton_core::{AnimeId, TitleLanguage};
use seiton_torrent::clients::ClientTorrent;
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
pub fn load_secrets() -> ClientSecrets {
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
    /// Episodes a click is looking for a release for.
    pub searching: HashSet<(AnimeId, u32)>,
    /// The selected client is being asked for its transfers.
    pub polling: bool,
    /// Downloads waiting for a closed API client, or for one being started (#285).
    pub client_wait: Option<seiton_torrent::ClientWait>,
    /// What the selected API client said last about its transfers (15.4), `None` until it did.
    pub transfers: Option<Vec<ClientTorrent>>,
    /// Why it does not answer now.
    pub out_of_reach: Option<String>,
    /// Transfers of the built-in client, which sends them when they change. Kept whichever
    /// client is selected: they go on after a switch.
    pub builtin_transfers: Vec<ClientTorrent>,
    /// Why the built-in client does not run, while it has something to do.
    pub builtin_error: Option<String>,
    /// Released-episode hints (TORRENTS 7.6): highest episode a search found per
    /// anime, raising the list's airing estimate (LIST-11).
    pub released: HashMap<AnimeId, u32>,
    /// Bumped whenever a cache changes.
    pub version: u64,
    /// Service calls too slow for the UI thread, run one after another (#254).
    jobs: Jobs,
}

impl TorrentRuntime {
    /// Episodes whose newest download failed.
    pub fn failed_episodes(&self) -> HashSet<(AnimeId, u32)> {
        let mut newest: HashMap<(AnimeId, u32), (i64, bool)> = HashMap::new();
        for d in &self.downloads {
            let (Some(id), Some((n, _))) = (d.media_id, d.episode) else {
                continue;
            };
            let job = (d.id, d.state == DownloadState::Failed);
            let known = newest.entry((id, n)).or_insert(job);
            *known = job.max(*known);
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
        self.torrent.client_wait = svc.client_wait();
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

    /// Downloads that need the user, for the sidebar: failed or on hold. Not those of adult shows
    /// while these are hidden.
    pub fn stuck_downloads(&self) -> usize {
        let t = &self.torrent;
        let stuck = |d: &&DownloadRequest| match d.state {
            DownloadState::Failed | DownloadState::Held => true,
            s if s.is_active() => false,
            DownloadState::Cancelled => false,
            _ => transfer(d, &|c| self.transfers_of(c)).is_some_and(|t| t.error.is_some()),
        };
        let shown = |d: &&DownloadRequest| !self.hides_adult(d.media_id);
        t.downloads.iter().filter(stuck).filter(shown).count()
    }

    /// Whether what belongs to this anime is hidden because it is for adults.
    pub fn hides_adult(&self, id: Option<AnimeId>) -> bool {
        !self.settings.content.show_adult
            && id
                .and_then(|id| self.anime(id))
                .is_some_and(|a| a.is_nsfw())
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
        self.torrent.client_wait = svc.client_wait();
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
                self.torrent.client_wait = svc.client_wait();
            }
            TorrentEvent::ClientWaitChanged => {
                self.torrent.client_wait = svc.client_wait();
                self.torrent.builtin_error = svc.builtin_error();
            }
            TorrentEvent::DownloadFinished {
                ok,
                message,
                add_to_list,
                ..
            } => {
                self.torrent.downloads = svc.downloads();
                self.torrent.client_wait = svc.client_wait();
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
                if !matches!(
                    self.page(),
                    Page::Torrents | Page::Schedule | Page::Anime(_)
                ) {
                    return;
                }
            }
            // The watcher sees the files too, but only once the whole folder is quiet.
            TorrentEvent::FilesCompleted => {
                if self.settings.library.watch_folders {
                    self.scan_library(false, false, cx);
                }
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
        s.torrent.client_wait = svc.client_wait();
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
            library.available = l
                .anime_ids()
                .map(|id| (id, l.episodes(id).iter().copied().collect()))
                .collect();
            library.folders = l.folders();
        }
        seen = Some(key);
        s.services.torrents.set_library(library);
    })
    .detach();
}
