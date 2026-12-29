//! seiton-torrent: downloads that follow the Schedule (#438), the search for releases and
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
//! // seiton_platform::shell::notify (NotificationKind::NewEpisodes opens the Torrents page)
//! ```
//!
//! Wiring the app must do: `set_online` on `SyncEvent::Connectivity`, `list_changed` after
//! list edits/pulls, `set_library(LibraryInfo)` after indexing,
//! `set_mapping_fetch` once (a search fetches a missing episode mapping through it),
//! `set_config` when the title language or user changes.
//!
//! # Public API for the UI
//!
//! * Torrents page (TOR-05), downloads (14): `downloads` ([`download::DownloadRequest`] rows), `retry_download`,
//!   `cancel_download`, `remove_download`; on hold (#285, `settings.download.queue_start`
//!   holds every new download, `queue_held`): `start_download`, `start_held_downloads`,
//!   `hold_download`. A closed API client (#285):
//!   `client_wait` ([`service::ClientWait`], event `ClientWaitChanged`), `start_client`,
//!   `client_reachable`, `found_client`. Client transfers (15.4): `transfers`,
//!   `builtin_transfers`, `transfer_action`. `set_proxy`: the app's proxy for the built-in
//!   client, which waits for it (#392); its own is `settings.clients.builtin.proxy`.
//! * Find-torrents drawer (12): `search_torrents(SearchRequest)` -> [`service::SearchResponse`]
//!   ([`search::TorrentPreview`]), `download_results`, plus [`search::download_info`] /
//!   [`search::should_look_for_batches`] / [`search::provider_settings`];
//!   `torrent_files(link)` lists a `.torrent`'s files for "Select files...".
//! * Released-episode hint (7.6): `released_episode(id)` / `released_episode_hints()` (kv
//!   `torrent.released_episodes`); the app raises the list's airing estimate with it
//!   (`seiton_core::Anime::last_aired_episode_hinted`).
//! * Automatic downloads (8.11, #438): `settings().automatic` switches them on; the episodes of
//!   the Schedule's My list then download when they are out ([`follow`]). `schedule_changed`:
//!   the air times changed. `shows` / `edit_show`: what a show has of its own ([`follow::Show`]:
//!   on or off, group, quality and kind), `prefer_like` (the star), `needs_choice`, event
//!   `AutomaticChanged`.
//! * One episode by a click: `want_episode` and `download_episode`, with the release
//!   [`pick::pick`] takes for automatic downloads too.
//! * `rules_notice` / `dismiss_rules_notice`: the one-time notice of what an update could not
//!   take along ([`carry`]).
//! * Settings (11): `settings`/`set_settings` ([`settings::TorrentSettings`], persisted in the
//!   store's `kv`), `sources`/`save_source`/`delete_source` ([`feed::builtin_sources`],
//!   [`feed::SUBSPLEASE_PRESETS`]), `test_client(kind)`,
//!   `anime_prefs`/`set_anime_prefs` (MEDIA-13), `cache_bytes`, `clear_cache`.
//! * Events: [`service::TorrentEvent`]; notification texts in [`notify`].
//!
//! # Layout
//!
//! Pure: [`model`], [`feed`] (RSS + per-source extraction), [`magnet`] (hashes, bencode),
//! [`examine`] (identification with `seiton-matching`), [`filter`] and [`prefs`] (the filters
//! before #438, which [`carry`] reads once), [`format`] (Taiga's `%var%`/`$func()` engine),
//! [`search`], [`follow`], [`pick`], [`download`], [`notify`], [`util`]. IO: [`repo`]
//! (torrent-owned SQLite tables, own migration counter), [`net`] (HTTP transport, launcher),
//! [`clients`] (qBittorrent,
//! Transmission), `builtin` (the embedded engine, feature `builtin-client`, #361), [`lookup`] (store -> anime views/identifier), [`service`].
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
//! * Long jobs run one at a time on the service loop. App shutdown interrupts a search for the
//!   Schedule; download jobs are never interrupted.
//! * Transmission JSON-RPC 2.0 (U-4) is switched on per client instance when its
//!   `session-get` reports `rpc-version-semver >= 6`; the classic protocol stays the default.

#[cfg(feature = "builtin-client")]
pub mod builtin;
pub mod carry;
pub mod clients;
pub mod download;
pub mod examine;
pub mod feed;
pub mod filter;
pub mod follow;
pub mod format;
pub mod lookup;
pub mod magnet;
pub mod model;
pub mod net;
pub mod notify;
pub mod pick;
pub mod prefs;
pub mod preload;
pub mod qbit_config;
pub mod repo;
pub mod search;
pub mod service;
pub mod settings;
pub mod stated;
pub mod stream_play;
pub mod util;
mod xml;

pub use model::{
    AnimeLookup, AnimeView, FeedSource, LibraryInfo, MediaId, ParsedRelease, SnapshotLookup,
    SourceKind, TorrentItem,
};
pub use net::{Http, Launcher, ReqwestHttp, SystemLauncher};
pub use notify::{Notification, NotificationKind};
pub use service::{
    ClientWait, Clock, CompletedFiles, DownloadResult, INSPECT_CONCURRENCY, INSPECT_PAUSE,
    InspectOutcome, SearchRequest, SearchResponse, ServiceConfig, StreamSearchOutcome, SystemClock,
    TokioClock, TorrentEvent, TorrentService, TransferAction,
};
pub use settings::{ClientKind, ClientSecrets, TorrentSettings};
