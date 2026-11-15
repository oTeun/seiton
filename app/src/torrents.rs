//! Torrent wiring (TOR-01..15): starts `seiton-torrent`'s service loop on tokio, pumps its
//! events into [`AppState`], keeps the UI caches the Torrents pages read, routes
//! notifications, mirrors library availability and stores client passwords in the OS
//! keyring.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{App, Context, Entity, SharedString};
use seiton_core::{AnimeId, TitleLanguage};
use seiton_torrent::automatic::{CheckSummary, Verdict, Waiting, verdicts};
use seiton_torrent::download::{DownloadRequest, DownloadState};
use seiton_torrent::examine::{display_group, display_title, episode_text, video_text};
use seiton_torrent::filter::Filter;
use seiton_torrent::repo::{ArchiveEntry, RulesNotice};
use seiton_torrent::util::format_size;
use seiton_torrent::{
    AnimeLookup as _, ClientSecrets, ExaminedFeed, FeedSource, ItemState, NotificationKind,
    ServiceConfig, SnapshotLookup, TorrentCategory, TorrentEvent, TorrentSettings,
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

/// An archive entry with what its row shows and filters on, worked out once when the archive
/// changes instead of on every render (#253).
pub struct ArchiveRow {
    pub entry: ArchiveEntry,
    /// For the filter field.
    pub title_lower: String,
    /// Local "YYYY-MM-DD" and "HH:MM" of `entry.created_at`, at UTC offset `offset`.
    day: String,
    time: String,
    offset: i32,
}

impl ArchiveRow {
    /// Local day and time of the entry at `offset`, the current UTC offset: the cached pair
    /// while the offset is the one it was worked out at, else worked out again, so a daylight
    /// saving change or a new time zone does not leave old times on screen.
    pub fn day_time(&self, offset: i32) -> (Cow<'_, str>, Cow<'_, str>) {
        if offset == self.offset {
            return (Cow::Borrowed(&self.day), Cow::Borrowed(&self.time));
        }
        let (day, time) = local_day_time(self.entry.created_at, offset);
        (Cow::Owned(day), Cow::Owned(time))
    }
}

/// The archive as the Archive tab shows it.
pub fn archive_rows(entries: Vec<ArchiveEntry>) -> Arc<Vec<ArchiveRow>> {
    let offset = chrono::Local::now().offset().local_minus_utc();
    Arc::new(
        entries
            .into_iter()
            .map(|entry| archive_row(entry, offset))
            .collect(),
    )
}

fn archive_row(entry: ArchiveEntry, offset: i32) -> ArchiveRow {
    let (day, time) = local_day_time(entry.created_at, offset);
    ArchiveRow {
        title_lower: entry.title.to_lowercase(),
        day,
        time,
        offset,
        entry,
    }
}

/// "YYYY-MM-DD" and "HH:MM" of `at` at UTC offset `offset`.
fn local_day_time(at: i64, offset: i32) -> (String, String) {
    // `format_local` is "YYYY-MM-DD HH:MM".
    let stamp = seiton_torrent::util::format_local(at, offset);
    match stamp.split_once(' ') {
        Some((day, time)) => (day.to_string(), time.to_string()),
        None => (stamp, String::new()),
    }
}

/// UI caches of the torrent service, refreshed on its events.
#[derive(Default)]
pub struct TorrentRuntime {
    pub feed: Arc<ExaminedFeed>,
    /// Shared, so a render takes a reference instead of copying every row (#253).
    pub rows: Arc<Vec<FeedRow>>,
    pub status: Option<SharedString>,
    pub checking: bool,
    pub new_results: bool,
    pub downloads: Vec<DownloadRequest>,
    pub filters: Vec<Filter>,
    pub archive: Arc<Vec<ArchiveRow>>,
    pub sources: Vec<FeedSource>,
    pub settings: TorrentSettings,
    /// The one-time notice after the auto-downloader's rules became Torrent preferences.
    pub rules_notice: Option<RulesNotice>,
    /// Automatic downloads (8.11): releases waiting for a better one, and the last check.
    pub waiting: Vec<Waiting>,
    pub last_check: Option<CheckSummary>,
    /// Feed verdicts by item key (8.11.4), refreshed when the feed, downloads, waiting
    /// releases, filters or settings change.
    pub verdicts: Arc<HashMap<String, Verdict>>,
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

/// Covers episode `n`: `lo..=hi` with `lo` 0 read as 1; numberless releases never do.
fn covers((lo, hi): (u32, u32), n: u32) -> bool {
    hi > 0 && lo.max(1) <= n && n <= hi
}

/// What the anime page's "Automatic downloads" line knows about the next episode.
pub struct NextEpisode<'a> {
    /// The next episode to watch; `None` when the anime is not in the list or nothing is left.
    pub episode: Option<u32>,
    pub in_list: bool,
    pub automatic: bool,
    pub new_episodes: seiton_torrent::prefs::NewEpisodes,
    /// Due time of a release of the episode waiting for a better one.
    pub waiting: Option<i64>,
    pub downloading: bool,
    /// Feed verdicts of the releases covering the episode.
    pub verdicts: Vec<&'a Verdict>,
}

impl NextEpisode<'_> {
    /// One sentence on what happens to the next episode (#165).
    pub fn line(&self, now: i64) -> String {
        use seiton_torrent::prefs::NewEpisodes;
        if self.new_episodes == NewEpisodes::Never {
            return "Never: every release of this anime is skipped.".into();
        }
        let Some(n) = self.episode else {
            return if self.in_list {
                "No episode left to download.".into()
            } else {
                "Not in your list. Your filters decide; the default ones skip anime not in the \
                 list, even with Always."
                    .into()
            };
        };
        if self.downloading {
            return format!("Episode {n} is downloading.");
        }
        if let Some(at) = self.waiting {
            return format!(
                "Episode {n} waits for a better release until {}.",
                crate::pages::torrents::clock_time(at, now)
            );
        }
        let any = |f: &dyn Fn(&Verdict) -> bool| self.verdicts.iter().find(|v| f(v));
        if any(&|v| *v == Verdict::WillDownload).is_some() {
            return format!("Episode {n} is in the feed and downloads at the next check.");
        }
        if any(&|v| *v == Verdict::Selected).is_some() {
            return format!(
                "Episode {n} is in the feed and selected; automatic downloads are off."
            );
        }
        if let Some(Verdict::Held(h)) = any(&|v| matches!(v, Verdict::Held(_))) {
            return format!("Episode {n}: {}.", h.label());
        }
        if let Some(Verdict::Skipped(r)) = any(&|v| matches!(v, Verdict::Skipped(_))) {
            return format!("Episode {n} is in the feed but skipped: {r}.");
        }
        if let Some(Verdict::Outranked(r)) = any(&|v| matches!(v, Verdict::Outranked(_))) {
            return format!("Episode {n} is in the feed but not picked: {r}.");
        }
        if self.automatic {
            format!("Episode {n} is not in the feed yet.")
        } else {
            format!("Episode {n} is not in the feed yet. Automatic downloads are off.")
        }
    }
}

impl TorrentRuntime {
    /// The anime page's view of the next episode (#165), from the caches.
    pub fn next_episode(
        &self,
        id: AnimeId,
        episode: Option<u32>,
        in_list: bool,
    ) -> NextEpisode<'_> {
        let new_episodes = seiton_torrent::prefs::find(&self.filters, id)
            .prefs
            .new_episodes;
        let mut out = NextEpisode {
            episode,
            in_list,
            automatic: self.settings.automatic.enabled,
            new_episodes,
            waiting: None,
            downloading: false,
            verdicts: Vec::new(),
        };
        let Some(n) = episode else {
            return out;
        };
        out.waiting = self
            .waiting
            .iter()
            .find(|w| w.media_id == id && covers(w.episode, n))
            .map(|w| w.due_at);
        out.downloading = self.downloads.iter().any(|d| {
            d.media_id == Some(id)
                && d.episode.is_some_and(|e| covers(e, n))
                && (d.state.is_active() || d.state == DownloadState::HandedOff)
        });
        out.verdicts = self
            .rows
            .iter()
            .filter(|r| r.media_id == Some(id) && covers(r.episode_range, n))
            .filter_map(|r| self.verdicts.get(&r.key))
            .collect();
        out
    }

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
        let rows: Vec<FeedRow> = feed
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
        self.torrent.rows = Arc::new(rows);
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
        let verdicts: HashMap<String, Verdict> = t
            .feed
            .items
            .iter()
            .map(|i| i.item.key.clone())
            .zip(v)
            .collect();
        self.torrent.verdicts = Arc::new(verdicts);
        self.torrent.would_download = would_download;
    }

    /// Re-read every cache from the service.
    pub fn refresh_torrents(&mut self) {
        let svc = self.services.torrents.clone();
        self.torrent.settings = svc.settings();
        self.torrent.downloads = svc.downloads();
        self.torrent.filters = svc.filters();
        self.torrent.rules_notice = svc.rules_notice();
        self.torrent.waiting = svc.waiting();
        self.torrent.last_check = svc.last_check();
        self.torrent.archive = archive_rows(svc.archive());
        self.torrent.sources = svc.sources();
        self.rebuild_feed_rows();
        self.torrent.version += 1;
    }

    pub fn refresh_torrent_settings(&mut self) {
        self.torrent.settings = self.services.torrents.settings();
        self.torrent.sources = self.services.torrents.sources();
        self.torrent.rules_notice = self.services.torrents.rules_notice();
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
                self.torrent.archive = archive_rows(svc.archive());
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
            TorrentEvent::ArchiveChanged => self.torrent.archive = archive_rows(svc.archive()),
            TorrentEvent::SettingsChanged => self.refresh_torrent_settings(),
            TorrentEvent::AutomaticChanged => {
                self.torrent.waiting = svc.waiting();
                self.torrent.last_check = svc.last_check();
                self.refresh_verdicts();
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

    // The library follows the index: availability (7.2 LocalEpisodeAvailable, automatic
    // downloads), each anime's folder and the library folders (download destination, #172).
    let mut seen: Option<(Option<usize>, Vec<PathBuf>)> = None;
    cx.observe(state, move |state, cx| {
        let s = state.read(cx);
        let key = (
            s.library.as_ref().map(|l| Arc::as_ptr(l) as usize),
            s.settings.library.folders.clone(),
        );
        if seen.as_ref() == Some(&key) {
            return;
        }
        let mut library = seiton_torrent::LibraryInfo {
            roots: key.1.clone(),
            ..Default::default()
        };
        if let Some(l) = &s.library {
            library.available = l
                .anime_ids()
                .map(|id| (id, l.episodes(id).iter().copied().collect()))
                .collect();
            library.folders = l.folders();
        }
        seen = Some(key);
        s.services.torrents.set_library(library);
        // The cached views carry the anime folders.
        state.update(cx, |s, _| s.torrent.lookup = None);
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_torrent::automatic::Held;
    use seiton_torrent::prefs::NewEpisodes;

    fn next(verdicts: Vec<&Verdict>) -> NextEpisode<'_> {
        NextEpisode {
            episode: Some(5),
            in_list: true,
            automatic: true,
            new_episodes: NewEpisodes::LikeOthers,
            waiting: None,
            downloading: false,
            verdicts,
        }
    }

    /// #253: what the Archive tab filters on and shows is worked out once per entry.
    #[test]
    fn archive_rows_carry_their_filter_text_and_local_time() {
        let entry = ArchiveEntry {
            id: 1,
            title: "[Group] Sousou no FRIEREN - 12".into(),
            info_hash: None,
            media_id: None,
            episode: Some(12),
            source_id: None,
            reason: "downloaded".into(),
            // 2024-03-29 16:35 UTC.
            created_at: 1_711_730_100,
        };
        let row = archive_row(entry, 3600);
        assert_eq!(row.title_lower, "[group] sousou no frieren - 12");
        let (day, time) = row.day_time(3600);
        assert!(matches!(
            (&day, &time),
            (Cow::Borrowed(_), Cow::Borrowed(_))
        ));
        assert_eq!((day.as_ref(), time.as_ref()), ("2024-03-29", "17:35"));
        assert_eq!(row.entry.id, 1);
        // A new UTC offset (daylight saving, another time zone) is not served the cached time.
        let (day, time) = row.day_time(9 * 3600);
        assert_eq!((day.as_ref(), time.as_ref()), ("2024-03-30", "01:35"));
    }

    #[test]
    fn the_next_episode_line_says_what_happens() {
        let will = Verdict::WillDownload;
        let held = Verdict::Held(Held::InLibrary);
        let skipped = Verdict::Skipped("Not your preferred release".into());
        assert!(
            next(vec![&skipped, &will])
                .line(0)
                .contains("downloads at the next check")
        );
        assert!(
            next(vec![&skipped, &held])
                .line(0)
                .contains("Already in your library")
        );
        assert!(
            next(vec![&skipped])
                .line(0)
                .contains("skipped: Not your preferred release")
        );
        assert_eq!(next(vec![]).line(0), "Episode 5 is not in the feed yet.");
        let mut n = next(vec![&will]);
        n.downloading = true;
        assert_eq!(n.line(0), "Episode 5 is downloading.");
        n.new_episodes = NewEpisodes::Never;
        assert!(n.line(0).starts_with("Never"));
        let mut done = next(vec![]);
        done.episode = None;
        assert_eq!(done.line(0), "No episode left to download.");
        assert!(covers((1, 12), 5) && covers((0, 5), 5) && !covers((0, 0), 5));
    }
}
