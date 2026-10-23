//! seiton-torrent: torrent feeds, Taiga's filter workflow with automatic downloads, Seanime's
//! auto-downloader (being merged into filters, #165) and
//! BitTorrent client integration (TOR-01..15, SET-TOR-01..03, SET-ADV-02 torrent part,
//! MEDIA-13, DATA-07 torrent part). Spec: `docs/specs/TORRENTS.md`.
//!
//! # Using it from the app
//!
//! ```text
//! let feeds = Arc::new(ReqwestHttp(app_http_client));          // proxied, gzip
//! let local = Arc::new(ReqwestHttp::local()?);                 // qBittorrent/Transmission
//! let (torrents, events) = TorrentService::new(store, feeds, local,
//!     Arc::new(SystemLauncher), Arc::new(SystemClock), ServiceConfig { data_dir, .. })?;
//! torrents.set_client_secrets(ClientSecrets { .. });            // passwords from the keyring
//! runtime.spawn({ let t = torrents.clone(); async move { t.run().await } });
//! // pump `events` (TorrentEvent) into AppState; show TorrentEvent::Notify with
//! // seiton_platform::shell::notify (NotificationKind::NewTorrents opens the Torrents page)
//! ```
//!
//! Wiring the app must do: `set_online` on `SyncEvent::Connectivity`, `list_changed` after
//! list edits/pulls, `set_library_availability(index.available per anime)` after indexing and
//! `library_scanned()` after a scan, `set_config` when the title language or user changes.
//!
//! # Public API for the UI
//!
//! * Torrents page (TOR-05): [`TorrentService::feed`] -> [`ExaminedFeed`] (items with
//!   [`ItemState`], [`TorrentCategory`], parsed release, identified anime). Commands:
//!   `check_now`, `reload_cached` (Ctrl+click), `search(title)`, `search_anime(id)`,
//!   `clear_search`, `mark(keys, checked)`, `discard(keys)`, `discard_marked`,
//!   `download(keys)`, `download_marked`, `discard_all_for_anime(key)`,
//!   `select_fansub(key)`, `explain(key)` (decision trace), `next_check_at` (countdown).
//!   Row helpers: [`examine::display_title`], [`examine::display_group`],
//!   [`examine::episode_text`], [`examine::video_text`], [`util::format_size`],
//!   [`util::format_local`].
//! * Filters (TOR-03/04, SET-TOR-03): `filters`, `set_filters` (settings OK), `reset_filters`,
//!   `fansub_groups`, `set_fansub_filter`; [`filter`] holds the types, labels, operator lists
//!   per element ([`filter::Element::operators`]) and [`filter::presets`] for the wizard;
//!   [`filter_io`] exports Seiton XML, Seiton JSON and the share string (no import, #153).
//! * Archive (16): `archive`, `archive_remove`, `archive_clear`.
//! * Downloads (14): `downloads` ([`download::DownloadRequest`] rows), `retry_download`,
//!   `cancel_download`, `remove_download`. Client transfers (15.4): `transfers`,
//!   `transfer_action`.
//! * Find-torrents drawer (12): `search_torrents(SearchRequest)` -> [`service::SearchResponse`]
//!   ([`search::TorrentPreview`]), `download_results`, plus [`search::download_info`] /
//!   [`search::should_look_for_batches`] / [`search::provider_settings`];
//!   `torrent_files(link)` lists a `.torrent`'s files for "Select files...".
//! * Released-episode hint (7.6): `released_episode(id)` / `released_episode_hints()` (kv
//!   `torrent.released_episodes`); the app raises the list's airing estimate with it
//!   (`seiton_core::Anime::last_aired_episode_hinted`).
//! * Automatic downloads (8.11, #165): `settings().automatic` switches them on; every check
//!   then downloads what the filters select. `waiting` / `download_waiting_now` /
//!   `skip_waiting` (wait for a better release), `last_check` ([`automatic::CheckSummary`]),
//!   event `AutomaticChanged`; [`automatic::reason_label`] gives an item's skip reason from
//!   [`model::Decision`].
//! * Auto-downloader (13, being replaced by automatic downloads): `rules`/`save_rule`/`delete_rule`/`remove_finished_rules`,
//!   `profiles`/`save_profile`/`delete_profile`, `autodl_items`/`download_autodl_item`/
//!   `remove_autodl_item`, `run_autodl_now`, `simulate(rule_id)`.
//! * Settings (11): `settings`/`set_settings` ([`settings::TorrentSettings`], persisted in the
//!   store's `kv`), `sources`/`save_source`/`delete_source` ([`feed::builtin_sources`],
//!   [`feed::SUBSPLEASE_PRESETS`]), `test_feed(url)`, `test_client(kind)`,
//!   `anime_prefs`/`set_anime_prefs` (MEDIA-13), `cache_stats`, `clear_torrent_files`,
//!   `clear_feed_cache`.
//! * Events: [`service::TorrentEvent`]; notification texts in [`notify`].
//!
//! # Layout
//!
//! Pure: [`model`], [`feed`] (RSS + per-source extraction), [`magnet`] (hashes, bencode),
//! [`examine`] (identification with `seiton-matching`, categories, filter passes),
//! [`filter`], [`filter_io`], [`format`] (Taiga's `%var%`/`$func()` engine), [`search`],
//! [`autodl`], [`automatic`], [`download`], [`notify`], [`util`]. IO: [`repo`] (torrent-owned SQLite tables,
//! own migration counter), [`net`] (HTTP transport, launcher), [`clients`] (qBittorrent,
//! Transmission), [`lookup`] (store -> anime views/identifier), [`service`].
//!
//! # Deviations beyond the spec's D-1..D-42
//!
//! * Times are unix seconds and media ids are `seiton_core::AnimeId` (the codebase's types).
//! * Settings live in the store `kv` (`torrent.settings`), not `settings.json` (the store
//!   cannot depend on this crate); per-anime search preferences live in the torrent-owned
//!   `torrent_anime_pref` table instead of new `anime_user` columns.
//! * No `net` cargo feature: the crate always builds the service (tests use fakes).
//! * A small lenient XML reader replaces `quick-xml`.
//! * Search "best releases" (Nyaa trusted) are not forced to be batches (Seanime's SeaDex
//!   assumption does not hold for Nyaa).
//! * Smart select runs Seanime's analyzer (force-match + hydrator with the cached AniZip
//!   mapping of the target only, no relation trees) and also skips files habari types as
//!   OP/ED/PV..., which Seanime's NC patterns miss ("ED1").
//! * Long jobs run one at a time on the service loop. A manual check or a feed search
//!   preempts a running automatic check or auto-downloader run (2.3; the run starts over
//!   afterwards); app shutdown preempts them too. Download jobs are never interrupted.
//! * The weak-prefer sibling scan (8.7) is bucketed by the identity fields the filter does not
//!   constrain (21.5), with identical results to the plain scan.
//! * Categorization also treats Seanime NC patterns and non-video trailing extensions
//!   (`.flac`) as Other, because habari does not report them.
//! * Transmission JSON-RPC 2.0 (U-4) is switched on per client instance when its
//!   `session-get` reports `rpc-version-semver >= 6`; the classic protocol stays the default.

pub mod autodl;
pub mod automatic;
pub mod clients;
pub mod download;
pub mod examine;
pub mod feed;
pub mod filter;
pub mod filter_io;
pub mod format;
pub mod lookup;
pub mod magnet;
pub mod model;
pub mod net;
pub mod notify;
pub mod repo;
pub mod search;
pub mod service;
pub mod settings;
pub mod util;
mod xml;

pub use model::{
    AnimeLookup, AnimeView, ExaminedFeed, ExaminedItem, FeedSource, ItemState, MediaId,
    ParsedRelease, SnapshotLookup, SourceKind, TorrentCategory, TorrentItem,
};
pub use net::{Http, Launcher, ReqwestHttp, SystemLauncher};
pub use notify::{Notification, NotificationKind};
pub use service::{
    Clock, RunSummary, SearchRequest, SearchResponse, ServiceConfig, SystemClock, TokioClock,
    TorrentEvent, TorrentService,
};
pub use settings::{ClientKind, ClientSecrets, TorrentSettings};
