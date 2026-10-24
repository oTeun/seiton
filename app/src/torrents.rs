//! Torrent wiring (TOR-01..15): starts `seiton-torrent`'s service loop on tokio, pumps its
//! events into [`AppState`], keeps the UI caches the Torrents pages read, routes
//! notifications, mirrors library availability and stores client passwords in the OS
//! keyring.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{App, Context, Entity, SharedString};
use seiton_core::{AnimeId, TitleLanguage};
use seiton_torrent::autodl::{AutoDlItem, AutoDlProfile, AutoDlRule};
use seiton_torrent::automatic::{CheckSummary, Verdict, Waiting, verdicts};
use seiton_torrent::download::{DownloadRequest, DownloadState};
use seiton_torrent::examine::{display_group, display_title, episode_text, video_text};
use seiton_torrent::filter::Filter;
use seiton_torrent::repo::ArchiveEntry;
use seiton_torrent::util::format_size;
use seiton_torrent::{
    AnimeLookup as _, ClientSecrets, ExaminedFeed, FeedSource, ItemState, NotificationKind,
    RunSummary, ServiceConfig, SnapshotLookup, TorrentCategory, TorrentEvent, TorrentSettings,
};

use crate::nav::Page;
use crate::state::{AppState, OrLog};

/// Keyring account names for the client passwords (never written to disk in plain text).
pub const QBT_SECRET: &str = "qbittorrent-password";
pub const TRANSMISSION_SECRET: &str = "transmission-password";

/// Notification action id that opens the Torrents page.
pub const NOTIFY_ACTION: &str = "torrents:new";

/// Service configuration from the app settings.
pub fn service_config(
    data_dir: &std::path::Path,
    title_language: TitleLanguage,
    username: &str,
) -> ServiceConfig {
    ServiceConfig {
        data_dir: data_dir.to_path_buf(),
        title_language,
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

/// One row of the feed table, precomputed when the feed changes (9.3).
#[derive(Clone, Debug)]
pub struct FeedRow {
    pub key: String,
    pub group: TorrentCategory,
    pub state: ItemState,
    pub title: SharedString,
    pub raw_title: SharedString,
    pub parsed_title: String,
    pub episode: SharedString,
    /// Sort key: (first, last) episode numbers.
    pub episode_range: (u32, u32),
    pub release_group: SharedString,
    pub resolution: String,
    pub size: SharedString,
    pub size_bytes: u64,
    pub video: SharedString,
    pub seeders: Option<u32>,
    pub leechers: Option<u32>,
    pub downloads: Option<u32>,
    pub date: SharedString,
    pub pub_date: Option<i64>,
    pub description: SharedString,
    /// `file_name.ext` of the parsed release (9.3 column 9).
    pub filename: SharedString,
    pub new_episode: bool,
    pub media_id: Option<AnimeId>,
    pub airing: seiton_torrent::model::SeriesStatus,
    pub info_link: Option<String>,
    pub link: String,
    pub magnet: Option<String>,
}

/// UI caches of the torrent service, refreshed on its events.
#[derive(Default)]
pub struct TorrentRuntime {
    pub feed: Arc<ExaminedFeed>,
    pub rows: Vec<FeedRow>,
    pub status: Option<SharedString>,
    pub checking: bool,
    pub new_results: bool,
    pub downloads: Vec<DownloadRequest>,
    pub filters: Vec<Filter>,
    pub rules: Vec<AutoDlRule>,
    pub profiles: Vec<AutoDlProfile>,
    pub items: Vec<AutoDlItem>,
    pub archive: Vec<ArchiveEntry>,
    pub sources: Vec<FeedSource>,
    pub settings: TorrentSettings,
    pub autodl_running: bool,
    pub last_run: Option<RunSummary>,
    /// Automatic downloads (8.11): releases waiting for a better one, and the last check.
    pub waiting: Vec<Waiting>,
    pub last_check: Option<CheckSummary>,
    /// Feed verdicts by item key (8.11.4), refreshed when the feed, downloads, waiting
    /// releases, filters or settings change.
    pub verdicts: HashMap<String, Verdict>,
    /// With automatic downloads off: how many feed items turning them on would download now
    /// (the Feed's setup card).
    pub would_download: usize,
    /// Last "is the API client reachable" probe: (ok, version or error, checked at).
    pub client_status: Option<(bool, String, i64)>,
    pub client_probe_running: bool,
    /// Client transfers (15.4), polled while the Downloads tab is visible.
    pub transfers: Option<Result<Vec<seiton_torrent::clients::ClientTorrent>, String>>,
    /// Released-episode hints (TORRENTS 7.6): highest episode seen in a feed per anime,
    /// raising the list's airing estimate (LIST-11). Re-read whenever the feed changes.
    pub released: HashMap<AnimeId, u32>,
    /// Bumped whenever a cache changes.
    pub version: u64,
    lookup: Option<Arc<SnapshotLookup>>,
}

impl TorrentRuntime {
    /// Downloads not handed off yet (toolbar badge).
    pub fn pending_downloads(&self) -> usize {
        self.downloads
            .iter()
            .filter(|d| d.state != DownloadState::HandedOff && d.state != DownloadState::Cancelled)
            .count()
    }
}

impl AppState {
    /// Title language and user for `%user%`, from the settings and the account.
    pub fn torrent_config(&self) -> ServiceConfig {
        let user = self.viewer.as_ref().map_or_else(
            || self.settings.account.username.clone(),
            |v| v.name.clone(),
        );
        service_config(self.services.dirs.root(), self.title_language(), &user)
    }

    /// Anime views for torrent rows (cached until the list changes).
    pub fn torrent_lookup(&mut self) -> Arc<SnapshotLookup> {
        if let Some(l) = &self.torrent.lookup {
            return l.clone();
        }
        let l = Arc::new(self.services.torrents.anime_lookup());
        self.torrent.lookup = Some(l.clone());
        l
    }

    /// The list or titles changed: re-identify torrents and drop the cached views.
    pub fn torrent_list_changed(&mut self) {
        self.torrent.lookup = None;
        self.services.torrents.list_changed();
    }

    fn rebuild_feed_rows(&mut self) {
        let feed = self.services.torrents.feed();
        let lookup = self.torrent_lookup();
        let offset = chrono::Local::now().offset().local_minus_utc();
        // Hidden items are kept for "Show hidden (N)"; the page filters them out.
        self.torrent.rows = feed
            .items
            .iter()
            .map(|it| {
                let anime = it.media_id.and_then(|id| lookup.anime(id));
                FeedRow {
                    key: it.item.key.clone(),
                    group: display_group(it),
                    state: it.state,
                    title: display_title(it, lookup.as_ref()).into(),
                    raw_title: it.item.title.clone().into(),
                    parsed_title: it.parsed.title.clone(),
                    episode: episode_text(it).into(),
                    episode_range: it.episode_range(),
                    release_group: it.parsed.release_group.clone().into(),
                    resolution: it.parsed.video_resolution.clone(),
                    size: if it.item.size > 0 {
                        format_size(it.item.size).into()
                    } else {
                        SharedString::default()
                    },
                    size_bytes: it.item.size,
                    video: video_text(&it.parsed).into(),
                    seeders: it.item.seeders,
                    leechers: it.item.leechers,
                    downloads: it.item.downloads,
                    date: match it.item.pub_date {
                        Some(t) => seiton_torrent::util::format_local(t, offset).into(),
                        None => it.item.pub_date_raw.clone().into(),
                    },
                    pub_date: it.item.pub_date,
                    description: it
                        .item
                        .description
                        .chars()
                        .take(255)
                        .collect::<String>()
                        .into(),
                    filename: if it.parsed.file_extension.is_empty() {
                        it.parsed.file_name.clone().into()
                    } else {
                        format!("{}.{}", it.parsed.file_name, it.parsed.file_extension).into()
                    },
                    new_episode: it.new_episode,
                    media_id: it.media_id,
                    airing: anime.map(|a| a.airing_status).unwrap_or_default(),
                    info_link: it.item.info_link.clone(),
                    link: it.item.link.clone(),
                    magnet: it.item.magnet.clone(),
                }
            })
            .collect();
        self.torrent.feed = feed;
        self.refresh_verdicts();
        // Examining the feed may have raised the hints.
        self.torrent.released = self.services.torrents.released_episode_hints();
    }

    /// Recompute the Feed verdicts from the caches (8.11.4).
    fn refresh_verdicts(&mut self) {
        let lookup = self.torrent_lookup();
        let t = &self.torrent;
        let downloading: Vec<_> = t
            .downloads
            .iter()
            .filter(|d| !matches!(d.state, DownloadState::Failed | DownloadState::Cancelled))
            .filter_map(|d| Some((d.media_id?, d.episode?.0, d.episode?.1)))
            .collect();
        let on = t.settings.automatic.enabled;
        let run = |automatic| {
            verdicts(
                &t.feed.items,
                lookup.as_ref(),
                &downloading,
                &t.waiting,
                &t.filters,
                automatic,
            )
        };
        let v = run(on);
        let would_download = if on {
            0
        } else {
            run(true)
                .iter()
                .filter(|v| **v == Verdict::WillDownload)
                .count()
        };
        self.torrent.verdicts = t
            .feed
            .items
            .iter()
            .map(|i| i.item.key.clone())
            .zip(v)
            .collect();
        self.torrent.would_download = would_download;
    }

    /// Re-read every cache from the service.
    pub fn refresh_torrents(&mut self) {
        let svc = self.services.torrents.clone();
        self.torrent.settings = svc.settings();
        self.torrent.downloads = svc.downloads();
        self.torrent.filters = svc.filters();
        self.torrent.rules = svc.rules();
        self.torrent.profiles = svc.profiles();
        self.torrent.items = svc.autodl_items();
        self.torrent.waiting = svc.waiting();
        self.torrent.last_check = svc.last_check();
        self.torrent.archive = svc.archive();
        self.torrent.sources = svc.sources();
        self.rebuild_feed_rows();
        self.torrent.version += 1;
    }

    pub fn refresh_torrent_settings(&mut self) {
        self.torrent.settings = self.services.torrents.settings();
        self.torrent.sources = self.services.torrents.sources();
        self.refresh_verdicts();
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

    fn torrent_status(&mut self, text: String, flash: bool) {
        if flash && self.page() == Page::Torrents {
            self.flash(text.clone(), false);
        }
        self.torrent.status = Some(text.into());
    }

    pub fn on_torrent_event(&mut self, ev: TorrentEvent, cx: &mut Context<Self>) {
        let svc = self.services.torrents.clone();
        match ev {
            TorrentEvent::FeedChanged => self.rebuild_feed_rows(),
            TorrentEvent::NewResultsAvailable => self.torrent.new_results = true,
            TorrentEvent::Status(s) => self.torrent_status(s, true),
            TorrentEvent::CheckStarted { host, manual } => {
                self.torrent.checking = true;
                self.torrent_status(format!("Checking new torrents via {host}..."), manual);
            }
            TorrentEvent::CheckFinished { ok, message } => {
                self.torrent.checking = false;
                if !ok && self.page() == Page::Torrents {
                    self.flash(message.clone(), true);
                }
                self.torrent.status = Some(message.into());
                if self.torrent.feed.query.is_none() {
                    self.torrent.new_results = false;
                }
            }
            // The app's notification switch covers every torrent notification.
            TorrentEvent::Notify(_) if !self.settings.notifications.torrents => {}
            TorrentEvent::Notify(n) => {
                if n.kind == NotificationKind::NewTorrents {
                    seiton_platform::shell::notify_with_action(
                        &n.title,
                        &n.body,
                        "Show",
                        NOTIFY_ACTION,
                    );
                } else {
                    seiton_platform::shell::notify(&n.title, &n.body);
                }
            }
            TorrentEvent::DownloadsChanged => {
                self.torrent.downloads = svc.downloads();
                self.refresh_verdicts();
            }
            TorrentEvent::DownloadFinished {
                ok,
                message,
                add_to_list,
                ..
            } => {
                self.torrent.downloads = svc.downloads();
                self.torrent.archive = svc.archive();
                // 14.6: "Add to my list (Planning)" applies after a successful download; the
                // job carries the choice, so it survives a restart (#8).
                if let Some(id) = add_to_list
                    && self.is_unlisted(id)
                    && let Some(anime) = self.services.store.get_anime(id).or_log("the anime")
                {
                    self.add_to_list(&anime, seiton_core::ListStatus::Planning, cx);
                }
                if ok {
                    self.torrent_status(message, true);
                } else {
                    self.flash(message.clone(), true);
                    self.torrent.status = Some(message.into());
                }
            }
            TorrentEvent::FiltersChanged => {
                self.torrent.filters = svc.filters();
                self.refresh_verdicts();
            }
            TorrentEvent::ArchiveChanged => self.torrent.archive = svc.archive(),
            TorrentEvent::SettingsChanged => self.refresh_torrent_settings(),
            TorrentEvent::AutoDlRunStarted => self.torrent.autodl_running = true,
            TorrentEvent::AutoDlRunFinished(summary) => {
                self.torrent.autodl_running = false;
                if !summary.message.is_empty() {
                    self.torrent_status(summary.message.clone(), true);
                }
                self.torrent.last_run = Some(summary);
                self.torrent.items = svc.autodl_items();
                self.torrent.downloads = svc.downloads();
            }
            TorrentEvent::AutomaticChanged => {
                self.torrent.waiting = svc.waiting();
                self.torrent.last_check = svc.last_check();
                self.refresh_verdicts();
            }
            TorrentEvent::AutoDlChanged => {
                self.torrent.rules = svc.rules();
                self.torrent.profiles = svc.profiles();
                self.torrent.items = svc.autodl_items();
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
    state.update(cx, |s, _| {
        s.torrent.settings = svc.settings();
        s.torrent.downloads = svc.downloads();
        s.torrent.released = svc.released_episode_hints();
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

    // Library availability (7.2 LocalEpisodeAvailable, auto-downloader) follows the index.
    let mut seen: Option<usize> = None;
    cx.observe(state, move |state, cx| {
        let s = state.read(cx);
        let ptr = s.library.as_ref().map(|l| Arc::as_ptr(l) as usize);
        if ptr == seen {
            return;
        }
        seen = ptr;
        let available: HashMap<AnimeId, Vec<u32>> = s
            .library
            .as_ref()
            .map(|l| {
                l.anime_ids()
                    .map(|id| (id, l.episodes(id).to_vec()))
                    .collect()
            })
            .unwrap_or_default();
        let svc = s.services.torrents.clone();
        svc.set_library_availability(available);
        svc.library_scanned();
    })
    .detach();
}
