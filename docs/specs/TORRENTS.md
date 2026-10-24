# Seiton torrents subsystem specification (feeds, filters, auto-downloader, clients)

Status: implementation-ready draft v1. Owner crate: `seiton-torrent` (LATER milestone). Feature IDs covered: TOR-01..TOR-15, SET-TOR-01..03, SET-ADV-02 (torrent part), MEDIA-13, DATA-07 (torrent part), STAT-03, SHELL-04 (torrent notifications). Master index: `docs/FEATURES.md`. Architecture: `docs/ARCHITECTURE.md`. Matching port: `docs/recon/seanime_matching.md`.

Source path abbreviations used throughout (paths inside the upstream repositories; clone commands in CONTRIBUTING.md, "Reference sources"):

| Abbrev | Root |
|---|---|
| `T1` | [erengy/taiga](https://github.com/erengy/taiga) `src/v1` (legacy Win32 Taiga, the only complete torrent implementation; the Qt tree `taiga/src/{gui,track,...}` has no torrent code, only `base/rss.hpp` structs and a disabled "Torrents" sidebar stub in `gui/main/navigation_widget.cpp:108`) |
| `SEA` | [5rahim/seanime](https://github.com/5rahim/seanime) `internal` (Go) |
| `SEAWEB` | [5rahim/seanime](https://github.com/5rahim/seanime) `seanime-web/src/app/(main)` (React UI, used only to recover UI field names/labels) |
| `HAB` | [5rahim/habari](https://github.com/5rahim/habari) at v0.1.12 (filename parser) |

Priority tiers used in this document (they map to implementation order inside the LATER milestone):

- **P0** = Taiga base: feeds, examine, filters, Torrents page, download to external client, archive, settings. Everything Taiga had that is not excluded in section 24.
- **P1** = Seanime parity chosen by the product owner: auto-downloader rules, qBittorrent/Transmission API clients, per-anime smart search, batch handling.
- **P2** = optional refinements listed explicitly (marked "P2"). Nothing marked P2 blocks P0/P1.

Conventions: "MUST/SHOULD/MAY" are normative. `T1:file:function` cites Taiga, `SEA:path:function` cites Seanime. "Quirk" marks a behaviour ported on purpose even though it looks odd. "Deviation D-n" marks an intentional difference from the sources (collected in section 25).

---

## 1. Goals and non-goals

### 1.1 Goals

1. Reproduce Taiga's feed/filter workflow completely: fetch an RSS feed, identify each release against the user's anime, classify (Anime/Batch/Other), pre-select what the user wants via ordered filters (discard/select/prefer, all/any, options, per-anime scope), let the user tick/untick, then download selected items. Every filter element, operator, action, option, preset, column, menu item, setting and default in `T1` is specified (sections 7-11).
2. Add Seanime's auto-downloader as a second, independent automation path: per-anime rules (title comparison contains/likely, season check, episode type recent/selected, resolutions, release groups, additional terms, excluded terms, constraints, destination, providers, profiles with scoring and delay) with Seanime's exact matching logic (section 13).
3. Match torrent names to episodes with Seiton's port of Seanime matching (habari parser + matcher + hydrator + episode mapping provider), not with Taiga's Anitomy/trigram code (sections 7 and 12).
4. Download through: OS default handler or a custom application (magnet or `.torrent`), qBittorrent Web API v2, Transmission RPC (sections 14, 15).
5. Feeds supported: Nyaa.si, AnimeTosho, SubsPlease, TokyoTosho, AniDex, plus user-defined generic RSS URLs (section 5).
6. Offline-first (DATA-09): last feed results, filters, archive, download queue and auto-downloader queue are persisted in SQLite and render without network; nothing is lost across restarts; queued downloads resume when the network or the client returns (section 19).
7. Pure-core testability: parsing, examine, filter engine, rule matching, query building and format variables are pure Rust with no IO or gpui (architecture principle 3). Ported fixtures from Taiga and Seanime tests run headless (section 22).
8. Lightweight: zero background work when the feature is disabled; one timer task per enabled scheduler; no polling while the Torrents page is hidden except explicit P2 monitors.

### 1.2 Non-goals

Full list with reasons is in section 24. In short: no built-in BitTorrent engine (no libtorrent/anacrolix), no debrid, no torrent streaming, no provider-extension runtime or JS plugins, no hook/event plugin API, no Discord/HTTP/mIRC/Twitter sharing, no defunct feeds (nyaa.net, Pantsu, minglong, ShanaProject, acgnx, AnimeBytes title hack), no Windows-registry lookup of the default `.torrent` handler, no Taiga anime-relations redirection file, no MAL/Kitsu ids, no auto-select scoring for streaming.

---

## 2. Architecture

### 2.1 Crate and module layout

`crates/torrent` (`seiton-torrent`). Dependencies: `seiton-core` (Anime, ListEntry, enums), `seiton-parse` (habari), `seiton-matching`, `seiton-mapping` (trait only), `seiton-store` (connection handle). No gpui. Network types (`reqwest`) only in `service::*` modules behind the `net` cargo feature so `--no-default-features` builds a pure crate for headless tests.

```
seiton-torrent/src/
  lib.rs
  model/            // section 3: plain data types, serde derives, no IO
    item.rs  filter.rs  rule.rs  client.rs  settings.rs  enums.rs
  feed/             // pure
    rss.rs          // RSS 2.0 parse (quick-xml), namespace elements, entity decode, tidy
    source.rs       // SourceKind detection, per-source extraction (section 5)
    size.rs         // parse_size / format_size / resolution helpers
    magnet.rs       // info-hash extraction, magnet build/parse
  examine/          // pure: section 7
    parse.rs identify.rs categorize.rs pipeline.rs
  filter/           // pure: section 8
    element.rs operator.rs eval.rs prefer.rs preset.rs xml.rs json.rs helpers.rs translate.rs
  format/           // pure: section 20 (format variables/functions)
  search/           // pure: section 12 (query builders, batch logic, previews)
  autodl/           // pure: section 13 (matching, scoring, state machine decisions)
  service/          // IO (feature "net"): fetch, cache, scheduler, downloads, clients
    http.rs feed_service.rs download_service.rs autodl_service.rs scheduler.rs
    client/{mod.rs, external.rs, qbittorrent.rs, transmission.rs}
    monitor.rs      // P2 availability monitor
  repo/             // rusqlite repositories over seiton-store::Store (section 4)
```

Pure modules receive everything through small traits so they are trivially mockable:

```rust
pub trait Clock { fn now(&self) -> DateTime<Utc>; fn today_local(&self) -> NaiveDate; }

/// Read-only view of user/anime data needed by examine, filters and rules.
pub trait AnimeLookup {
    fn anime(&self, id: MediaId) -> Option<AnimeView>;      // None = not known locally
    fn list_entries(&self) -> Vec<MediaId>;                 // candidate pool for identification
    fn is_episode_available(&self, id: MediaId, ep: u32) -> bool; // library index (LIBR-05); false if unknown
}
pub struct AnimeView {
    pub id: MediaId,
    pub preferred_title: String,          // per title-language setting
    pub titles: Vec<String>,              // romaji, english, native, synonyms (user + AniList)
    pub search_title_override: Option<String>, // MEDIA-13
    pub use_first_synonym_for_search: bool,    // Taiga "use alternative"
    pub user_synonyms: Vec<String>,
    pub my_status: MyStatus,              // NotInList when not in list
    pub airing_status: SeriesStatus,      // section 3.2 mapping
    pub series_type: SeriesType,
    pub episode_count: Option<u32>,       // total episodes, None = unknown (filter element yields -1)
    pub next_airing_episode: Option<u32>, // AniList nextAiringEpisode.episode
    pub date_start: Option<FuzzyDate>, pub date_end: Option<FuzzyDate>,
    pub notes: String,
    pub last_watched: u32,                // progress
    pub folder: Option<PathBuf>,
    pub format: MediaFormat, pub status: MediaStatus, // AniList raw values for rules/search
    pub end_date: Option<FuzzyDate>,
}
impl AnimeView {
    /// Seanime GetCurrentEpisodeCount: next_airing_episode-1 when airing, else the total; None = unknown (-1).
    pub fn current_episode_count(&self) -> Option<u32> {
        match self.next_airing_episode { Some(n) if n > 0 => Some(n - 1), _ => self.episode_count }
    }
}

pub trait ReleaseIdentifier {  // implemented by seiton-matching (section 7.3 contract)
    fn identify(&self, parsed: &ParsedRelease, ctx: &IdentifyContext) -> Option<Identification>;
}
pub trait MappingProvider { /* seiton-mapping: offset(media) -> u32, episodes map, anidb ids */ }
```

### 2.2 Services and data flow

`TorrentService` (tokio, owned by the app) wires the pure modules to IO. It exposes a command handle and an `async_channel` event stream to `AppState` (ARCHITECTURE "Runtime model").

```
                        +------------------+
 Timer (feed interval)->| FeedService      |--HTTP-->  feed URL
 UI "Check new torrents"|  fetch, snapshot |<--XML---
 UI search box          +--------+---------+
                                 | RawItem[]
                                 v
                    feed::source::extract (per source)
                                 v
              examine::pipeline (parse, identify, categorize,
                  new-episode mark, filters, archive, sort)   <- AnimeLookup, filters, archive
                                 v
                    ExaminedFeed  --event--> UI (Torrents page)
                                 |
              new selected items & new_action==Download
                                 v
 UI "Download marked" ---> DownloadService (persistent queue) --> ClientBackend {External|qBittorrent|Transmission}
                                 ^
 Timer (autodl interval) -> AutoDlService: fetch(latest + per-group searches) -> rule matching -> autodl_item rows
                                 -> DownloadService (when download_automatically) or manual queue
```

Rules:

- Examine is a pure function of `(raw items, filters, archive, anime data, settings, now)`. It MUST be re-runnable on cached items without network (used when filters are edited, the list changes, the archive changes, or the app starts offline).
- The UI never mutates `ExaminedItem.state` directly; it sends commands (`Mark(keys, bool)`, `Discard(keys)`, ...) to the service, which updates the in-memory `ExaminedFeed` and emits an event. Marks are session-only (Taiga: recomputed on next check); only Discard/Download write the archive.
- All SQLite access goes through the single `Store` writer (ARCHITECTURE). The service keeps the current `ExaminedFeed` in memory and mirrors nothing except `torrent_feed_snapshot` (raw items) and archive/queue tables.

### 2.3 Threading and cancellation

- One in-flight feed fetch per (source, query) key; a new manual check cancels a running automatic one; duplicate concurrent manual checks are coalesced.
- Client calls are serialized per client (qBittorrent cookie jar, Transmission session-id) through one async mutex.
- All long operations accept a `CancellationToken`; app shutdown cancels and persists queue state.

---

## 3. Domain model (Rust)

Types live in `model/`. All derive `Clone, Debug, Serialize, Deserialize` unless noted. `MediaId = i64` (AniList id).

### 3.1 Feed and item types

```rust
#[derive(Copy, Clone, Eq, PartialEq, Hash)]
pub enum SourceKind { NyaaSi, AnimeTosho, SubsPlease, TokyoTosho, AniDex, Generic }

pub struct FeedSource {
    pub id: String,             // "nyaa" | "animetosho" | "subsplease" | "tokyotosho" | "anidex" | "custom:<uuid>"
    pub name: String,
    pub kind: SourceKind,       // auto-detected from host for custom URLs, overridable
    pub latest_url: String,     // full RSS URL
    pub search_url: Option<String>, // contains %title% placeholder (section 6.3)
    pub enabled: bool, pub builtin: bool, pub position: i32,
}

/// One <item> as parsed from RSS, before source-specific extraction. Mirrors rss::Item (T1 base/rss.cpp).
pub struct RawItem {
    pub title: String, pub link: String, pub description: String,
    pub author: String, pub comments: String, pub pub_date: String,
    pub category: Option<RssCategory>,      // {domain, value}: first <category> only (Taiga keeps the first)
    pub enclosure: Option<RssEnclosure>,    // {url, length: String, mime}
    pub guid: Option<RssGuid>,              // {value, is_permalink (default true when attribute absent)}
    pub ns: BTreeMap<String, String>,       // every child element whose qualified name contains ':' -> text; key keeps prefix, e.g. "nyaa:seeders"
}

/// Item after source extraction. Stored in ExaminedItem; also what the UI needs.
pub struct TorrentItem {
    pub key: ItemKey,                // stable id, see 5.7
    pub source_id: String,
    pub title: String,               // entity-decoded title (Taiga: FeedItem.title)
    pub link: String,                // download URL (.torrent) or magnet:, after source fix-ups
    pub info_link: Option<String>,   // details page
    pub magnet: Option<String>,
    pub info_hash: Option<String>,   // lowercase 40-hex (or base32 converted), if known
    pub size: u64,                   // bytes, 0 = unknown
    pub seeders: Option<u32>, pub leechers: Option<u32>, pub downloads: Option<u32>,
    pub pub_date: Option<DateTime<Utc>>, pub pub_date_raw: String,
    pub description: String,         // tidied (5.5)
    pub feed_category: String,       // RSS <category> value or nyaa:category
    pub hint_category: Option<TorrentCategory>, // set by source parse (AniDex Batch)
    pub extra: BTreeMap<String,String>, // e.g. nyaa:trusted, nyaa:remake, nyaa:categoryId
    pub guid: Option<RssGuid>,
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum TorrentCategory { Anime, Batch, Other }   // group order in UI: Anime(0), Batch(1), Other(2)

#[derive(Copy, Clone, Eq, PartialEq)]
pub enum ItemState { Blank, DiscardedNormal, DiscardedInactive, DiscardedHidden, Selected }
impl ItemState {
    pub fn is_discarded(self) -> bool { matches!(self, DiscardedNormal|DiscardedInactive|DiscardedHidden) }
    /// sort priority, lower first: Selected 0, Blank 1, DiscardedNormal 2, DiscardedInactive 3, DiscardedHidden 4
    pub fn priority(self) -> u8 { ... }
}

pub struct ParsedRelease {      // projection of habari::Metadata (section 7.1)
    pub title: String,          // Taiga "anime title"
    pub release_group: String,
    pub video_resolution: String, // raw ("1080p", "1920x1080")
    pub video_terms: Vec<String>, // joined with ' ' for display and for the video_type element
    pub audio_terms: Vec<String>, pub source_terms: Vec<String>,
    pub episode_numbers: Vec<u32>,  // as parsed; 0..2 typically (range = first,last)
    pub episode_alt: Vec<u32>, pub volume_numbers: Vec<u32>,
    pub season_numbers: Vec<u32>, pub part_numbers: Vec<u32>,
    pub release_version: u32,       // default 1
    pub release_information: Vec<String>, // BATCH, COMPLETE, REMUX, ...
    pub anime_type: Vec<String>,
    pub file_name: String, pub file_extension: String, pub file_checksum: String,
    pub episode_title: String, pub year: Option<u32>,
    pub language: Vec<String>, pub subtitles: Vec<String>,
}
impl ParsedRelease {
    pub fn episode_range(&self) -> (u32, u32); // (first,last) of episode_numbers; (0,0) when none
    pub fn episode_high(&self) -> u32; pub fn episode_low(&self) -> u32;
    pub fn is_episode_range(&self) -> bool;    // >=2 numbers and high > low (T1 episode_util.cpp:IsEpisodeRange)
}

pub struct ExaminedItem {
    pub item: TorrentItem,
    pub parsed: ParsedRelease,
    pub media_id: Option<MediaId>,          // identified anime (episode_data.anime_id > 0)
    pub episode: Option<(u32, u32)>,        // relative episode range after identification/redirect
    pub category: TorrentCategory,
    pub new_episode: bool,                  // episode_high > last_watched
    pub state: ItemState,
    pub trace: Vec<FilterTrace>,            // decision log (debug / "Why?" action), section 8.9
}
pub struct ExaminedFeed { pub source_id: String, pub query: Option<String>, pub fetched_at: Option<DateTime<Utc>>, pub from_cache: bool, pub items: Vec<ExaminedItem> }
```

### 3.2 Anime-related enums used by filters

Numeric values are frozen because filter values are stored/exported as numbers (Taiga compatibility, `T1:track/feed_filter_manager.cpp` presets use `ToWstr(static_cast<int>(...))`):

```rust
#[repr(u8)] pub enum MyStatus     { NotInList=0, Watching=1, Completed=2, OnHold=3, Dropped=4, PlanToWatch=5 }
#[repr(u8)] pub enum SeriesStatus { Unknown=0, FinishedAiring=1, Airing=2, NotYetAired=3 }
#[repr(u8)] pub enum SeriesType   { Unknown=0, Tv=1, Ova=2, Movie=3, Special=4, Ona=5, Music=6 }
```

AniList mapping (used by `AnimeLookup` implementors; also fixes SYNC-05):

| AniList | Seiton value |
|---|---|
| list CURRENT, REPEATING | Watching (REPEATING keeps a separate `rewatching` flag, irrelevant to filters) |
| PLANNING | PlanToWatch; PAUSED | OnHold; COMPLETED; DROPPED |
| not in user list | NotInList |
| media RELEASING | Airing; HIATUS | Airing |
| FINISHED | FinishedAiring; CANCELLED | FinishedAiring (D-1: Taiga has no cancelled; treating it as finished keeps "airing" presets from matching dead shows) |
| NOT_YET_RELEASED | NotYetAired |
| format TV, TV_SHORT | Tv; MOVIE | Movie; SPECIAL | Special; OVA; ONA; MUSIC |

### 3.3 Filter types (full semantics in section 8)

```rust
pub enum FilterAction { Discard=0, Select=1, Prefer=2 }
pub enum MatchMode    { All=0, Any=1 }
pub enum DiscardOption{ Default=0, Deactivate=1, Hide=2 }      // "option" applies to Discard and Prefer
pub enum Element {                                              // order = Taiga enum order (also combo order in editor)
    MetaId, MetaStatus, MetaType, MetaEpisodes, MetaDateStart, MetaDateEnd,
    UserNotes, UserStatus, LocalEpisodeAvailable,
    EpisodeTitle, EpisodeNumber, EpisodeVersion, EpisodeGroup, EpisodeVideoResolution, EpisodeVideoType,
    FileTitle, FileCategory, FileDescription, FileLink, FileSize,
}
pub enum Operator { Equals, NotEquals, IsGreaterThan, IsGreaterThanOrEqualTo, IsLessThan, IsLessThanOrEqualTo,
                    BeginsWith, EndsWith, Contains, NotContains }
pub struct Condition { pub element: Element, pub op: Operator, pub value: String }
pub struct Filter {
    pub id: i64, pub name: String, pub enabled: bool,
    pub action: FilterAction, pub match_mode: MatchMode, pub option: DiscardOption,
    pub anime_ids: Vec<MediaId>,        // scope; empty = applies to all items
    pub conditions: Vec<Condition>,
}
pub struct FilterPreset { pub description: String, pub filter: Filter, pub is_default: bool }
```

### 3.4 Download and auto-downloader types

```rust
pub enum ClientKind { External, QBittorrent, Transmission }

pub struct DownloadRequest {          // one unit of work for DownloadService
    pub id: i64, pub origin: DownloadOrigin,          // Manual | Search | FilterAuto | Rule{rule_id, item_id}
    pub title: String, pub link: String, pub magnet: Option<String>, pub info_hash: Option<String>,
    pub info_link: Option<String>, pub source_id: String,
    pub media_id: Option<MediaId>, pub episode: Option<(u32,u32)>,
    pub destination: Option<PathBuf>,                  // resolved at enqueue time (14.3)
    pub file_selection: Option<FileSelection>,         // batch: None | Episodes(Vec<u32>) | Indices(Vec<u32>)
    pub state: DownloadState, pub attempts: u32, pub last_error: Option<String>, pub next_attempt_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>, pub torrent_file: Option<PathBuf>,
}
pub enum DownloadState { Queued, Fetching, Adding, HandedOff, Failed, Cancelled }

pub enum TitleComparison { Contains, Likely }
pub enum EpisodeType { Recent, Selected }
pub enum ConditionAction { Score, Block, Require }

pub struct AutoDlRule {
    pub id: i64, pub enabled: bool, pub media_id: MediaId, pub destination: PathBuf,
    pub profile_id: Option<i64>,
    pub release_groups: Vec<String>, pub resolutions: Vec<String>,
    pub episode_numbers: Vec<u32>, pub episode_type: EpisodeType,
    pub comparison_title: String, pub title_comparison: TitleComparison,
    pub additional_terms: Vec<String>, pub exclude_terms: Vec<String>,   // each entry may be comma-separated alternatives
    pub min_seeders: u32, pub min_size: String, pub max_size: String,    // "" = unset; strings like "500MB", "1.5GiB"
    pub custom_episode_offset: u32,                                       // Seanime customEpisodeNumberAbsoluteOffset
    pub providers: Vec<String>,                                           // source ids; empty = default sources
}
pub struct AutoDlProfile {
    pub id: i64, pub name: String, pub global: bool,
    pub release_groups: Vec<String>, pub resolutions: Vec<String>,        // resolutions ordered by preference
    pub conditions: Vec<ProfileCondition>,
    pub minimum_score: i32, pub min_seeders: u32, pub min_size: String, pub max_size: String,
    pub delay_minutes: u32, pub skip_delay_score: i32,
    pub providers: Vec<String>,
}
pub struct ProfileCondition { pub id: String, pub term: String, pub is_regex: bool, pub action: ConditionAction, pub score: i32 }

pub struct AutoDlItem {   // "queue" row of the auto-downloader (Seanime models.AutoDownloaderItem)
    pub id: i64, pub rule_id: i64, pub media_id: MediaId, pub episode: u32,
    pub link: String, pub hash: String, pub magnet: String, pub torrent_name: String,
    pub downloaded: bool, pub is_delayed: bool, pub delay_until: Option<DateTime<Utc>>, pub score: i32,
    pub torrent_json: String,             // serialized NormalizedTorrent (so delayed items survive)
    pub created_at: DateTime<Utc>, pub updated_at: DateTime<Utc>,
}
pub struct NormalizedTorrent { pub item: TorrentItem, pub parsed: ParsedRelease, pub source_id: String }
```

Client configuration types are in section 11.4/15.

---

## 4. Persistence

### 4.1 SQLite schema (migration `NNNN_torrents.sql`, owned by `seiton-store`)

All timestamps are unix seconds UTC (`INTEGER`). JSON columns hold `serde_json` arrays. `PRAGMA foreign_keys=ON`.

```sql
CREATE TABLE torrent_source (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL,
  latest_url TEXT NOT NULL, search_url TEXT,
  enabled INTEGER NOT NULL DEFAULT 1, builtin INTEGER NOT NULL DEFAULT 0, position INTEGER NOT NULL DEFAULT 0
);

-- Last raw result per (source, query). query_key = '' for the latest feed, otherwise normalized query
-- ("q:<lowercased trimmed title>" for feed search, "s:<sha1 of params>" for smart search). Offline display + re-examine.
CREATE TABLE torrent_feed_snapshot (
  source_id TEXT NOT NULL, query_key TEXT NOT NULL,
  fetched_at INTEGER NOT NULL, http_status INTEGER, etag TEXT, last_modified TEXT,
  channel_title TEXT, channel_link TEXT, item_count INTEGER NOT NULL,
  items_json BLOB NOT NULL,                       -- Vec<RawItem>
  PRIMARY KEY (source_id, query_key)
);
-- Housekeeping: keep the '' snapshot per source forever; keep at most 30 non-empty query snapshots, LRU by fetched_at.

CREATE TABLE torrent_filter (
  id INTEGER PRIMARY KEY, position INTEGER NOT NULL, name TEXT NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 1,
  action TEXT NOT NULL CHECK(action IN ('discard','select','prefer')),
  match_mode TEXT NOT NULL CHECK(match_mode IN ('all','any')),
  option TEXT NOT NULL CHECK(option IN ('default','deactivate','hide'))
);
CREATE TABLE torrent_filter_condition (
  filter_id INTEGER NOT NULL REFERENCES torrent_filter(id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  element TEXT NOT NULL,      -- shortcode (8.8), e.g. 'episode_group'
  operator TEXT NOT NULL,     -- 'equals','notequals','gt','ge','lt','le','beginswith','endswith','contains','notcontains'
  value TEXT NOT NULL,
  PRIMARY KEY (filter_id, position)
);
CREATE TABLE torrent_filter_anime (
  filter_id INTEGER NOT NULL REFERENCES torrent_filter(id) ON DELETE CASCADE,
  media_id INTEGER NOT NULL, PRIMARY KEY (filter_id, media_id)
);
CREATE INDEX torrent_filter_anime_media ON torrent_filter_anime(media_id);

-- Taiga history.xml equivalent. Keyed by exact title (Taiga) and, when known, info hash (Seiton addition).
CREATE TABLE torrent_archive (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  title TEXT NOT NULL UNIQUE, info_hash TEXT, media_id INTEGER, episode INTEGER,
  source_id TEXT, reason TEXT NOT NULL CHECK(reason IN ('downloaded','discarded','discard_all','rule')),
  created_at INTEGER NOT NULL
);
CREATE INDEX torrent_archive_hash ON torrent_archive(info_hash) WHERE info_hash IS NOT NULL;

-- Persistent replacement of Taiga's in-memory download_queue_.
CREATE TABLE torrent_download (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  origin TEXT NOT NULL, rule_id INTEGER, autodl_item_id INTEGER,
  title TEXT NOT NULL, link TEXT NOT NULL, magnet TEXT, info_hash TEXT, info_link TEXT, source_id TEXT,
  media_id INTEGER, episode_low INTEGER, episode_high INTEGER,
  destination TEXT, file_selection TEXT,           -- JSON: null | {"episodes":[..]} | {"indices":[..]}
  client TEXT NOT NULL,                            -- 'external'|'qbittorrent'|'transmission' at enqueue time
  state TEXT NOT NULL, attempts INTEGER NOT NULL DEFAULT 0, last_error TEXT, next_attempt_at INTEGER,
  torrent_file TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, handed_off_at INTEGER
);
CREATE INDEX torrent_download_state ON torrent_download(state, next_attempt_at);

CREATE TABLE autodl_profile (
  id INTEGER PRIMARY KEY, name TEXT NOT NULL, global INTEGER NOT NULL DEFAULT 0,
  release_groups TEXT NOT NULL DEFAULT '[]', resolutions TEXT NOT NULL DEFAULT '[]', conditions TEXT NOT NULL DEFAULT '[]',
  minimum_score INTEGER NOT NULL DEFAULT 0, min_seeders INTEGER NOT NULL DEFAULT 0,
  min_size TEXT NOT NULL DEFAULT '', max_size TEXT NOT NULL DEFAULT '',
  delay_minutes INTEGER NOT NULL DEFAULT 0, skip_delay_score INTEGER NOT NULL DEFAULT 0,
  providers TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE autodl_rule (
  id INTEGER PRIMARY KEY, enabled INTEGER NOT NULL DEFAULT 1, media_id INTEGER NOT NULL,
  destination TEXT NOT NULL, profile_id INTEGER REFERENCES autodl_profile(id) ON DELETE SET NULL,
  release_groups TEXT NOT NULL DEFAULT '[]', resolutions TEXT NOT NULL DEFAULT '[]',
  episode_numbers TEXT NOT NULL DEFAULT '[]', episode_type TEXT NOT NULL DEFAULT 'recent',
  comparison_title TEXT NOT NULL, title_comparison TEXT NOT NULL DEFAULT 'likely',
  additional_terms TEXT NOT NULL DEFAULT '[]', exclude_terms TEXT NOT NULL DEFAULT '[]',
  min_seeders INTEGER NOT NULL DEFAULT 0, min_size TEXT NOT NULL DEFAULT '', max_size TEXT NOT NULL DEFAULT '',
  custom_episode_offset INTEGER NOT NULL DEFAULT 0, providers TEXT NOT NULL DEFAULT '[]',
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
);
CREATE INDEX autodl_rule_media ON autodl_rule(media_id);

CREATE TABLE autodl_item (
  id INTEGER PRIMARY KEY AUTOINCREMENT, rule_id INTEGER NOT NULL, media_id INTEGER NOT NULL, episode INTEGER NOT NULL,
  link TEXT NOT NULL, hash TEXT NOT NULL DEFAULT '', magnet TEXT NOT NULL DEFAULT '', torrent_name TEXT NOT NULL,
  downloaded INTEGER NOT NULL DEFAULT 0, is_delayed INTEGER NOT NULL DEFAULT 0, delay_until INTEGER,
  score INTEGER NOT NULL DEFAULT 0, torrent_json TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
);
CREATE INDEX autodl_item_media ON autodl_item(media_id, episode);

-- Per-anime torrent preferences (MEDIA-13). Fansub preference is NOT here: it is a Prefer filter (8.10).
ALTER TABLE anime_user ADD COLUMN torrent_search_title TEXT;                 -- override for search %title%
ALTER TABLE anime_user ADD COLUMN torrent_use_first_synonym INTEGER NOT NULL DEFAULT 0; -- Taiga GetUseAlternative

-- Notified items (6.5, D-14): capped at 2000 rows, cleared together with the archive.
CREATE TABLE torrent_notified (key TEXT PRIMARY KEY, at INTEGER NOT NULL);

-- P2 availability monitor cache is in memory only (12.7). No table.

-- 003_automatic_waiting.sql (#165, 8.11.2): releases waiting for a better one.
CREATE TABLE auto_waiting (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  media_id INTEGER NOT NULL, episode_low INTEGER NOT NULL, episode_high INTEGER NOT NULL,
  item_json TEXT NOT NULL, rank_prefer INTEGER NOT NULL DEFAULT 0, rank_seeders INTEGER,
  created_at INTEGER NOT NULL, due_at INTEGER NOT NULL,
  UNIQUE(media_id, episode_low, episode_high)
);
```

Retention: `torrent_download` rows in `handed_off`/`cancelled` states are pruned after 30 days; `failed` rows stay until the user removes them or retries. `autodl_item` rows with `downloaded=1` are deleted after a library scan matches the episode (Seanime `CleanUpDownloadedItems`, `SEA:library/autoscanner/autoscanner.go:343`, triggers `DeleteDownloadedAutoDownloaderItems`); Seiton triggers the same cleanup after every library scan/index refresh completes and once at startup.

Archive trimming (Taiga `TorrentArchive::Save`): after every insert, if `archive_limit > 0` delete the oldest rows so at most `archive_limit` remain (insertion order = `id`). If `archive_limit == 0` the archive is not persisted (Taiga writes an empty file) but the in-memory set for the current session is kept (Taiga keeps `files_` in memory). Seiton: with limit 0 keep an in-memory `HashSet` only.

### 4.2 Settings JSON (`settings.json`, section `torrents`)

Defaults are normative. Taiga key in parentheses. Passwords are never in this file (keyring `seiton/torrent/qbittorrent`, `seiton/torrent/transmission`).

```jsonc
"torrents": {
  "discovery": {
    "source_id": "nyaa",            // (rss/torrent/source/address) Taiga default TokyoTosho; D-2 Seiton default Nyaa
    "custom_url": "",               // used when source_id == "custom"; any RSS URL
    "search_source_id": "nyaa",     // (rss/torrent/search/address) which source's search_url is used by search box/context menu
    "search_url_override": "",      // custom search URL containing %title%; wins when non-empty
    "auto_check": true,             // (options/autocheck)
    "check_interval_min": 60,       // (options/checkinterval) valid 10..=3600
    "new_action": "notify"          // (options/newaction) read once: "download" turns on automatic.enabled, then it is reset to "notify" (#165)
  },
  "download": {
    "client": "external",           // "external" | "qbittorrent" | "transmission"   (P1 adds the last two)
    "sort_by": "episode_number",    // (downloadsortby) "episode_number" | "release_date"
    "sort_order": "ascending",      // (downloadsortorder) "ascending" | "descending"
    "use_anime_folder": true,       // (autosetfolder)
    "fallback_on_folder": false,    // (autousefolder)
    "fallback_folder": "",          // (downloadpath)
    "create_subfolder": false,      // (autocreatefolder)
    "use_magnet": false,            // (downloadusemagnet) advanced
    "torrent_file_dir": "",         // (filedownloadpath) advanced; "" = <data_dir>/torrents/<source_id>/
    "subfolder_template": "%romaji%", // P2 (14.3.1); Taiga used the romaji title
    "trackers": [],                 // P2: extra trackers for generated magnets (empty = the fixed list in 5.6)
    "external": {
      "open": true,                 // (application/open) "Open downloaded .torrent files"
      "mode": "default",            // (application/mode) "default" (OS handler) | "custom"
      "path": "",                   // (application/path) custom executable; D-3 no Windows default path
      "extra_args": ""              // P2, appended before the file argument
    }
  },
  "filter": {
    "enabled": true,                // (filter/enabled)
    "archive_limit": 1000,          // (filter/archive_maxcount) advanced
    "filters_initialized": false    // D-23: set once defaults were installed; prevents re-seeding after the user clears the list
  },
  "identify": { "include_cached_airing": true },   // 7.3
  "clients": {
    "qbittorrent": { "host": "127.0.0.1", "port": 8080, "username": "", "path": "", "category": "", "tags": "", "add_paused": false, "auto_tmm": false, "sequential": false },
    "transmission": { "host": "127.0.0.1", "port": 9091, "username": "", "path": "", "tls": false }
  },
  "autodl": {
    "enabled": false,
    "interval_min": 20,             // Seanime: values < 15 are ignored and 20 is used; Seiton clamps to >= 15
    "download_automatically": true, // false = items go to the manual queue ("Manual action required")
    "strict_season_check": true,    // Seanime EnableSeasonCheck; D-4 default true (Seanime UI default false)
    "sources": ["nyaa"],            // default provider(s); Seanime "Default Provider"
    "per_rule_search": false,       // P2
    "notify": true
  },
  "automatic": {                   // 8.11 (#165): the filter path downloads by itself
    "enabled": false,               // "Download automatically"; on after migration for new_action == "download"
    "wait_minutes": 0,              // "Wait for a better release", 0..=1440, 0 = download at once
    "group_searches": true,         // also search the feed for groups named in filters (8.11.3)
    "notify": true,                 // 18.1 and 18.4
    "migrated": false               // new_action was folded in
  },
  "monitor": { "availability_enabled": true },   // P2
  "transfers": { "show_active_count": false }    // P2 (15.4)
}
```

Validation on load: unknown/invalid enum strings fall back to defaults; `automatic.wait_minutes` clamped to 0..1440; `check_interval_min` clamped to 10..3600; `autodl.interval_min` to 15..10080; `archive_limit` to 0..100000.

Migration from Taiga settings.xml (optional importer): `rss/torrent/*` keys map 1:1 as noted in parentheses; `rss/torrent/filter/item` elements import through the filter XML importer (8.8) with `anime` ids dropped unless the file is a Seiton export.

---

## 5. Feed sources and parsing (TOR-01, TOR-11)

### 5.1 Built-in sources

Kept: Nyaa.si, AnimeTosho, SubsPlease, TokyoTosho, AniDex. Dropped (TOR-11): nyaa.net, Pantsu (`nyaa.pantsu`, `nyaa.pt`), minglong, ShanaProject, acgnx, AnimeBytes (and its title-rewrite hack in `T1:track/feed_aggregator.cpp:ExamineData`). The dropped presets exist in `T1:ui/dlg/dlg_settings_page.cpp:325-336`.

| id | Name | Latest URL (preset) | Search URL (`%title%`) | Smart search | Notes |
|---|---|---|---|---|---|
| `nyaa` | Nyaa | `https://nyaa.si/?page=rss&c=1_2&f=0` | `https://nyaa.si/?page=rss&c=1_2&f=0&q=%title%` | episode, resolution, batch, best (trusted) | `c=1_2` = Anime - English-translated; `f=0` no filter (1 = no remakes, 2 = trusted only). Provides seeders/leechers/downloads/infoHash. No magnet in feed (built, 5.6). |
| `animetosho` | AnimeTosho (archive) | `https://animetosho.org/feed/rss2?only_tor=1` | `https://animetosho.org/feed/rss2?only_tor=1&q=%title%` | episode, resolution, batch; AniDB `aid`/`eid` when mapping has them | **Ships disabled** (frozen since 2026-05-09, see the live check below): left out of the Torrents page source dropdown unless it is the current source; still selectable in Settings > Torrents > Feeds and searched by Find torrents. `feed.animetosho.org` no longer exists; saved sources on it are rewritten on load (`feed::upgrade_feed_url`). `only_tor=1` items: link = view page, enclosure = the Nyaa `.torrent`, description is only `<strong>Total Size</strong>: 7.153 GB` (no magnet, no hash). The feed without `only_tor` has the magnet (base32) in the description. |
| `subsplease` | SubsPlease (1080p) | `https://subsplease.org/rss/?t&r=1080` | none | none (client-side filtering of latest only) | `t` = torrent links (`https://nyaa.si/view/<id>/torrent`; without it links are magnets). The `isPermaLink="false"` guid is the info hash (base32 with `t`), so hash and magnet come from it. `category` is `<Show> - 1080`. Other resolutions offered as separate presets: `r=720`, `r=480`, `r=all`. One group only, so Prefer-by-group filters are moot. |
| `tokyotosho` | TokyoTosho | `https://www.tokyotosho.info/rss.php?filter=1,11&zwnj=0` | `https://www.tokyotosho.info/rss.php?filter=1,11&zwnj=0&terms=%title%&searchName=true` | none | Taiga's default source. Category filter `1,11` as in Taiga (1 = Anime, 11 = Batch per Taiga default; verify). |
| `anidex` | AniDex | `https://anidex.info/rss/?cat=1&lang_id=1` | `https://anidex.info/rss/?cat=1&lang_id=1&q=%title%` | none | Marked "may be unavailable" in the UI. **Ships disabled** (502 on 2026-10-14), like AnimeTosho. |
| `custom:*` | user URL | user | optional user template | none | `SourceKind::Generic` unless the user picks a kind. |

Liveness note (uncertainty, U-1): outbound network access was blocked in the research sandbox (HTTP 403 from the egress proxy), so none of the URLs above could be fetched live. Assessment is by reputation as of the research cutoff: Nyaa.si (very active, occasional Cloudflare challenges, mirrors exist), AnimeTosho (active, stable feed host `feed.animetosho.org`), SubsPlease (active, the de-facto release group RSS at `subsplease.org/rss`), TokyoTosho (alive but historically slow and intermittently unreachable), AniDex (repeatedly offline or moved domains between 2022 and 2025; treat as least reliable). Implementation MUST therefore (a) treat every source failure as a normal state (section 19), (b) allow editing URLs and adding custom feeds, (c) ship an `#[ignore]`d online smoke test (`cargo test -p seiton-torrent -- --ignored feeds_alive`) and a documented `cargo xtask check-feeds` that fetches each preset and validates it parses to >= 1 item, so preset rot is caught by maintainers, not users. Preset URLs live in one table (`presets.rs`) so they can be updated without touching parsing code.

Live check 2026-10-14 (#5, `cargo test -p seiton-torrent --test feeds_alive -- --ignored --nocapture`, plus curl): Nyaa, SubsPlease and TokyoTosho latest and search feeds parse as expected (`terms=`/`searchName=` work). AnimeTosho froze all updates on 2026-05-09 and shut its storage/feed server in October 2026: `feed.animetosho.org` is NXDOMAIN at its authoritative name servers (not a local DNS problem), while `animetosho.org/feed/rss2` still answers with the frozen data, so the preset moved there and ships disabled (archive search only; expect it to stop working). AniDex answers 502 and ships disabled; `feeds_alive` skips it (`KNOWN_DOWN`). A generic RSS feed (AniRena, `https://www.anirena.com/rss`) is checked too. Trimmed live captures are in `crates/torrent/tests/fixtures/live/` with tests in `feed.rs`. Presets in this table are in `feed::builtin_sources`; disabled ones in `feed::DISABLED_PRESETS`.

### 5.2 Source detection

`detect_source(channel_link: &str) -> SourceKind` (`T1:track/feed_source.cpp:GetFeedSource`): parse the URL host, lowercase; return the first match by substring in this order: `anidex` -> AniDex; `animetosho` -> AnimeTosho; `nyaa.si` -> NyaaSi; `subsplease` -> SubsPlease; `tokyotosho` -> TokyoTosho; otherwise Generic. Detection input is the RSS `<channel><link>`; if that is empty fall back to the request URL host (D-6; Taiga only used channel link, and AnimeTosho/Nyaa always fill it). A `FeedSource` with an explicit `kind` skips detection. Removed hosts (`acgnx`, `animebytes`, `minglong`, `nyaa.net`, `nyaa.pantsu`, `nyaa.pt`) are no longer recognized and parse as Generic.

### 5.3 RSS 2.0 parsing (`T1:base/rss.cpp`, `T1:track/feed.cpp:Feed::Load`)

Implementation: `quick-xml` reader (no DOM needed) producing `RawItem`s; text nodes are trimmed (Taiga `parse_trim_pcdata`).

1. Root MUST be `<rss><channel>`. Otherwise return `FeedError::NotRss` ("Invalid feed"). (Atom support: P2, not in Taiga.)
2. Channel: `title`, `link`, `description` child texts (empty string if missing).
3. For each `<item>` child of `channel`:
   - `title`, `link`, `description`, `author`, `comments`, `pubDate` = child text.
   - `category`: only the FIRST `<category>` child is read: `domain` attribute and text (`RssCategory{domain,value}`).
   - `enclosure`: FIRST `<enclosure>`: attributes `url`, `length`, `type`.
   - `guid`: FIRST `<guid>`: `isPermaLink` attribute as bool with default `true` when absent; text as `value`.
   - Namespace elements: every direct child element whose qualified name contains `:` -> `ns[qualified_name] = text`. Do NOT resolve namespace URIs; keep the prefix literally (`nyaa:seeders`, `subsplease:size`). If the same name repeats the last wins.
4. Skip the item if `title` and `description` are both empty (RSS 2.0 rule).
5. Decode HTML entities in `title` and `description` (`DecodeHtmlEntities`): the XML parser has already unescaped one level; apply one more pass of named/numeric entity decoding (`html_escape::decode_html_entities`). This second pass is what turns AnimeTosho/TokyoTosho `&lt;a href=...&gt;` bodies into real tags for the extractors below.
6. Copy item order as in the document (newest first for all sources).
7. After all items are built, `detect_source` runs, then for each item `source::extract(kind, &mut item)` (5.4), then description tidy (5.5). Extraction MUST run before tidy because it reads HTML in the description.

Robustness: tolerate BOM, invalid UTF-8 (lossy), CDATA, missing `<channel><link>`, feeds with `<item>` count 0 (valid empty result, message "No new torrents found."), items lacking `guid`/`pubDate`. A response body starting with `<!DOCTYPE html` or `<html` is a block page: `FeedError::HtmlResponse` with the DDoS message when headers indicate one (6.2). Maximum body 10 MiB, maximum items 2000 (excess dropped).

### 5.4 Per-source extraction (`T1:track/feed_source.cpp:ParseFeedItemFromSource`)

All extractors operate on the entity-decoded, not-yet-tidied item. Helpers: `between(s, left, right)` = text after first `left` up to first `right` at or after that index, `""` if `left` not found; if `right` is empty return the rest of the string (Taiga `InStr(str, left, right)` semantics, including the empty-right quirk); `parse_size` in 5.6; `parse_magnet_link` = if `enclosure.url` starts with `magnet:` use it, else `between(description, "<a href=\"magnet:?", "\">")` and, when non-empty, prefix `magnet:?`.

| Source | Extraction |
|---|---|
| **NyaaSi** | `info_link = guid.value`. `size = parse_size(ns["nyaa:size"])` (e.g. "1.1 GiB"). `seeders/leechers/downloads = ns["nyaa:seeders"|"nyaa:leechers"|"nyaa:downloads"]` parsed as ints when the keys exist (absent = `None`). Seiton additions (D-7): `info_hash = ns["nyaa:infoHash"]` (40 hex); `magnet` built from hash (5.6) because the feed has none; `feed_category = ns["nyaa:category"]`; `extra["nyaa:trusted"]`, `extra["nyaa:remake"]`, `extra["nyaa:categoryId"]` copied. `link` stays the `.torrent` download URL from `<link>`. |
| **AnimeTosho** | If `link` contains `/view/` and `enclosure.url` is non-empty then `link = enclosure.url` (so the download link is the `.torrent`, not the HTML page). `info_link = guid.value`. `size = parse_size(between(description, "<strong>Total Size</strong>: ", "<"))`. `magnet = parse_magnet_link()`. |
| **SubsPlease** | `size = parse_size(ns["subsplease:size"])`. `feed_category = category.value` (e.g. "1080p"). Seiton addition: if `link` starts with `magnet:` set `magnet = link` and derive `info_hash`. `info_link` none. |
| **TokyoTosho** | `size = parse_size(between(description, "Size: ", "<"))`. `magnet = parse_magnet_link()`. `description = between(description, "Comment: ", "")` (rest of string after "Comment: ", empty if the marker is missing). `info_link = guid.value`. |
| **AniDex** | `size = parse_size(between(description, "Size: ", " |"))`. If `description` contains `" Batch "` (case-sensitive) set `hint_category = Batch`. `magnet = parse_magnet_link()`. Seiton addition: `info_link = guid.value` when `guid.is_permalink`. |
| **Generic** | Taiga: nothing. Seiton (D-8): `size = enclosure.length` as u64 when numeric (Pantsu behaviour generalized), `magnet = parse_magnet_link()`, `info_link = guid.value` when it is an http(s) permalink, `feed_category = category.value`. |

After extraction, for every kind: if `link` starts with `magnet:` and `magnet` is `None`, `magnet = Some(link)`; `info_hash` is derived from `magnet` (`xt=urn:btih:`) when not already set; `pub_date` is parsed (5.6).

### 5.5 Description tidy (`T1:track/feed.cpp:TidyFeedItemDescription`)

Applied to every item after extraction, in this exact order:

1. Replace `</p>` with `\n`; replace `<br/>` with `\n`; replace `<br />` with `\n` (Seiton adds `<br>` and `<BR>` to the list, D-9).
2. Strip all HTML tags (`<...>`).
3. Trim spaces and `\n` from both ends.
4. While the text contains `\n\n`, replace it with `\n`.
5. Replace each `\n` with `" | "`.
6. While the text contains two consecutive spaces, replace them with one.

The Torrents page truncates the description column to 255 chars (`LimitText(desc, 255)`, section 9.3).

### 5.6 Helper algorithms

**`parse_size(s) -> u64`** (`T1:base/file.cpp:ParseSizeString`): find the first char not in `0123456789.`; the prefix is the number, the rest (trimmed of `\r\n\t `) is the unit. Unit multipliers, case-insensitive full match: `KB`=1000, `KiB`=1024, `MB`=1_000_000, `MiB`=1_048_576, `GB`=1e9, `GiB`=1_073_741_824, `TB`=1e12, `TiB`=1_099_511_627_776; anything else (including empty) = 1. Result = `(multiplier as f64 * atof(number)) as u64`; `atof("")` = 0. Seiton extension (D-10): also accept `B`, `K`, `M`, `G`, `T` (binary) so `"1.4G"` works; Taiga returns 1 byte for those. Note: Seanime's `util.StringToBytes` (used by rule min/max size, 13.4) treats ALL units as binary (1024) including "KB"/"GB" - the two functions intentionally differ (feed text is decimal-aware, rule limits are binary). Keep both.

**`format_size(bytes) -> String`** (`ToSizeString`): `>= 2^40` "x.y TiB", `>= 2^30` GiB, `>= 2^20` MiB, `>= 2^10` KiB, else "N bytes"; one decimal (`ToWstr(double,1)` = fixed 1 decimal).

**Dates:** `pub_date_raw` kept verbatim. Parse with RFC 2822 (`chrono::DateTime::parse_from_rfc2822`), then fall back to a tolerant parser (missing weekday, `GMT`/`UT`/`Z`, 2-digit year, `+0000`); on failure `pub_date = None` (sorted last, shown raw). Display in local time, format `YYYY-MM-DD HH:MM` (Taiga `ConvertRfc822ToLocal`).

**Info hash and magnet:** `extract_info_hash(magnet)` finds `xt=urn:btih:<h>`; `h` is 40 hex (lowercased) or 32 base32 (decoded to hex); otherwise `None`. `build_magnet(hash, title)` = `magnet:?xt=urn:btih:{hash}&dn={pct(title)}` + one `&tr={pct(url)}` per tracker of the fixed list: `http://nyaa.tracker.wf:7777/announce`, `udp://open.stealth.si:80/announce`, `udp://tracker.opentrackr.org:1337/announce`, `udp://exodus.desync.com:6969/announce`, `udp://tracker.torrent.eu.org:451/announce`. Trackers are configurable in `torrents.download.trackers` (P2) and empty means DHT/PEX only. Info hash from a `.torrent` file: SHA-1 over the bencoded `info` dictionary (needs a small bencode reader; used in 14.5).

**Resolution helpers** (`T1:track/episode_util.cpp:GetVideoResolutionHeight`, `NormalizeVideoResolution`; SEA `util/parsing.go`): 

```rust
/// Taiga: height for filter comparisons and display.
pub fn resolution_height(s: &str) -> u32 {
    // "*###x###*"  (len > 6, contains 'x'): every char except the 'x' must be numeric (0-9) else 0; height = digits after the 'x'
    // "*###p"      (len > 3, ends with 'p'): all chars before 'p' numeric; height = that number
    // bare 1080/720/480 (numeric string): only those three values are accepted, everything else -> 0
    // otherwise 0
}
pub fn normalize_resolution(s: &str) -> String { let h = resolution_height(s); if h>0 { format!("{h}p") } else { s.to_string() } }
```
Note the branch structure: Taiga's `if (len > 6) {...} else if (len > 3) {...}` means strings longer than 6 without an `x` fall through to the numeric check, and "1080p" (len 5) goes to the `p` branch. Port structurally (test rows in 22.2).

Seanime's rule-side normalization (`SEA:util/parsing.go`):

```rust
/// NormalizeResolution: substring tests on lowercase, first hit wins, in this order.
"4k"|"2160" -> "2160p"; "2k"|"1440" -> "1440p"; "1080" -> "1080p"; "720" -> "720p"; "540" -> "540p"; "480" -> "480p"; "360" -> "360p"; "240" -> "240p"; "144" -> "144p"; else original
/// ExtractResolutionInt: same substring tests for 2160,1440,1080,720,540,480; otherwise Seanime runs
/// regexp ^\d{3,4}([pP])$ and Atoi(group 1) -- group 1 is the letter "p", so it ALWAYS fails and returns 0 (bug).
```
Seiton fixes the bug (D-11): `extract_resolution_int` returns the parsed digits for `^\d{3,4}[pP]$` (so "576p" = 576, "360p" = 360) instead of 0, otherwise rule resolution `["360p"]` would also match 576p releases. Test rows in 22.3.

### 5.7 Item identity and keys

`same_item(a, b)` (`T1:track/feed.cpp:FeedItem::operator==`), used by the Prefer sibling scan (8.7) and de-duplication:

1. If both `guid.is_permalink` and (`a.guid.value` or `b.guid.value` non-empty) and values equal -> same.
2. Else if (`a.link` or `b.link` non-empty) and links equal -> same.
3. Else if (`a.title` or `b.title` non-empty) and titles equal -> same.
4. Else different.

(Quirk: rule 1 only fires when BOTH guids are permalinks. SubsPlease uses `isPermaLink="false"` so it falls through to link equality.)

`ItemKey` (Seiton, stable across refreshes, used by UI selection and by the download queue instead of Taiga's fragile link lookup `FindFeedItemByLink`): `info_hash` when known, else `sha1(source_id "\n" guid.value-or-link-or-title)`. Two items with equal `ItemKey` in one feed are duplicates and only the first is kept (order preserved).

---

## 6. Fetching, caching and search URLs (TOR-01, TOR-06)

### 6.1 HTTP policy (`T1:track/feed_aggregator.cpp:CheckFeed`, `T1:taiga/http.cpp`)

- Client: shared `reqwest::Client` from the app HTTP layer (proxy settings SET-ADV-01, rustls, gzip). Request: `GET`, headers `Accept: application/rss+xml, application/xml;q=0.9, */*;q=0.8`, `Accept-Encoding: gzip` (Taiga sent `application/rss+xml, */*`), `User-Agent: Seiton/<version> (+<repo url>)` (Nyaa rejects empty UAs; Taiga used its own libcurl UA), conditional headers `If-None-Match`/`If-Modified-Since` when the stored snapshot has `etag`/`last_modified` (D-12, saves bandwidth; a `304` reuses the snapshot).
- Timeouts: connect 10 s, overall 30 s. Redirects: follow up to 5, https-to-http downgrade refused. Body cap 10 MiB. Manual and automatic checks use the same code path; only side effects differ (6.5).
- Per-host politeness: at most one in-flight request per host and a minimum 1.5 s spacing between requests to the same host (autodl searches use 2 requests/s per provider, `SEA:library/autodownloader/autodownloader_torrent.go` `limiter.NewLimiter(time.Second, 2)`).

### 6.2 Error taxonomy and status-bar text

Mapping from failure to user-visible message (kept verbatim where Taiga had one; `{host}` = URL host):

| Condition | Message (status bar / toast) | Cached list shown? |
|---|---|---|
| Transport error (DNS, connect, TLS, timeout) | `{transport message} ({code})` plus ` ({host})` for DNS/connect failures (`T1:taiga/http.cpp:to_string(Error)`) | yes, stale, "Offline/stale" chip |
| HTTP 403 and `Server` header starts with `ddos-guard` (case-insens), or 429/503 and `Server` starts with `cloudflare` | `Cannot connect to {host} because of DDoS protection (Server: {server header})` (`IsDdosProtectionEnabled`) | yes |
| HTTP 4xx/5xx otherwise | `{host} returned an error ({status} {reason})` | yes |
| HTTP 304 | "No changes since last check." (treated as success) | yes (re-examined) |
| Body is HTML / not RSS | `{host} did not return a valid RSS feed.` | yes |
| RSS parsed with 0 items | "No new torrents found." | shows empty list |

While a request is in flight the Torrents page toolbar shows `Checking new torrents via {host}...` (automatic checks do not set this text, only manual ones do: Taiga `if (!automatic) ChangeStatusText`) and progress `Checking new torrents via {host}... ({pct or size})` where `pct` = `current/total*100` if `Content-Length` known, else `format_size(current)`. During the request the toolbar buttons "Check new torrents" and "Discard all" and the list are disabled (`EnableInput(false)`); re-enabled on any completion or error.

### 6.3 Search URL construction

`%title%` in a search URL template is replaced by the URL-encoded query (percent-encoding of UTF-8; unreserved `A-Za-z0-9-._~` kept, space becomes `%20`; Taiga `Url::Encode`). If the template has no `%title%` the query is not injected (custom RSS without search). The template is `settings.discovery.search_url_override` if non-empty, else the `search_url` of `search_source_id`. Per-anime title selection (`T1:ui/dlg/dlg_torrent.cpp:Search(url, anime_id)`):

```
title = anime.search_title_override                      // MEDIA-13 (Seiton; Taiga has no override)
     ?? (anime.use_first_synonym_for_search && !user_synonyms.is_empty() ? user_synonyms[0] : anime.title())
```
where `anime.title()` is Taiga's `GetTitle()` = the romaji/"primary" title, NOT the display-language-preferred title (D-13: the UI language setting must not change search results; use romaji).

### 6.4 Snapshot semantics

- Every successful fetch upserts `torrent_feed_snapshot(source_id, query_key)`; channel title/link, validators and the raw item list are stored (`items_json`). Taiga stored `data/feed/<base64(host)>/feed.xml`; the DB row replaces it.
- "Load cached feed" (Ctrl+click on "Check new torrents", app start, offline, or re-examine after settings changes) loads the snapshot, runs the whole examine pipeline (section 7) and shows it with `from_cache = true` and the snapshot time in the status area ("Cached, checked 12 min ago").
- Startup: if `discovery.auto_check` is on, the UI first shows the cached feed instantly and refreshes in the background (stale-while-revalidate, DATA-10). A `Selected` item in a cached feed never triggers a notification or auto-download (only fresh automatic checks do, 17.2).

### 6.5 Check outcomes and side effects (`T1:track/feed_aggregator.cpp:HandleFeedCheck`, `T1:ui/ui.cpp:OnFeedCheck`)

On a successful response (manual or automatic): store snapshot -> parse -> examine -> clear the pending download queue of the *page* (Taiga `download_queue_.clear()`; in Seiton only the transient UI queue of "marked" downloads is cleared, persisted `torrent_download` rows are untouched) -> `success = any item has state Selected` -> status text `success ? "There are new torrents available!" : "No new torrents found."` -> refresh list, re-enable input. If the check was `automatic`: `new_action == Notify` -> notification (18.1) when `success`; `new_action == Download` -> `Download(marked)` immediately (14.1). Note the quirk: "new" means "Selected by filters", not "unseen since last check"; a feed that still contains last hour's selected item that was not downloaded/archived triggers the notification again on every check. Seiton mitigates the repeat (D-14): notifications are sent only for selected items whose `ItemKey` has not been notified before (persisted set `torrent_notified(key, at)` capped at 2000, cleared with the archive).

---

## 7. Examine pipeline (TOR-02)

`examine(raw: &[RawItem], ctx: &ExamineContext) -> Vec<ExaminedItem>` ports `T1:track/feed_aggregator.cpp:Aggregator::ExamineData` with Seiton matching.

```rust
pub struct ExamineContext<'a> {
    pub source: &'a FeedSource, pub kind: SourceKind,
    pub anime: &'a dyn AnimeLookup, pub identifier: &'a dyn ReleaseIdentifier,
    pub filters: &'a [Filter], pub filters_enabled: bool,
    pub archive: &'a dyn ArchiveLookup,           // contains(title), contains_hash(hash)
    pub debug_trace: bool, pub now: DateTime<Utc>,
}
```

### 7.1 Parse (habari)

For each item, `parsed = habari::parse(&item.title)` (title only; no path, no folder titles: Taiga `parse_path=false, streaming_media=false`). Map to `ParsedRelease`:

| ParsedRelease | habari::Metadata | Taiga equivalent |
|---|---|---|
| `title` | `Title` (NOT `FormattedTitle`; matcher additionally receives `FormattedTitle` as a variation) | `anime_title()` |
| `release_group` | `ReleaseGroup` | `release_group()` |
| `video_resolution` | `VideoResolution` (raw text) | `video_resolution()` |
| `video_terms` | `VideoTerm[]` in order; the string form is joined with a single space | `video_terms()` = `GetElementsAsString(kElementVideoTerm)` |
| `episode_numbers` | `EpisodeNumber[]` parsed to u32 (leading zeros stripped; non-numeric dropped) | `episode_number_range()` = (first, last) |
| `release_version` | first of `ReleaseVersion[]`, default 1 | `release_version()` default 1 |
| `volume_numbers` | `VolumeNumber[]` | `kElementVolumeNumber` |
| `release_information` | `ReleaseInformation[]` | `kElementReleaseInformation` |
| `anime_type` | `AnimeType[]` | `kElementAnimeType` |
| `file_name`, `file_extension` | `FileName`, `FileExtension` | `file_name_with_extension()` = name + "." + ext when ext non-empty |
| others | same-named habari fields | |

Episode "range" helpers: first/last of `episode_numbers` (`GetElementAsRange`); `episode_number()` for sorting = first; `episode_high()` = last; `is_episode_range()` requires >= 2 numbers and high > low.

### 7.2 Steps (in order; all steps are pure)

```
for each item:                                   // Stage A: identify
  1. parsed = parse(title)
  2. ident  = identify(parsed, item)             // 7.3
  3. media_id/episode set from ident (None if unidentified)
  4. if ident and episode valid for the media:   // T1: anime_item->SetLastAiredEpisodeNumber(episode)
       record_released_episode(media_id, episode_high)   // side effect via store hint (7.6)
  5. category = categorize(item, parsed)         // 7.4
for the feed as a whole:
  6. mark_new_episodes()                         // 7.5
  7. if filters_enabled: run_filters(prefer=false)    // pass 1: discard + select filters, 8.6
  8. if filters_enabled: run_filters(prefer=true)     // pass 2: prefer filters
  9. filter_archived()                           // 7.7
 10. select_one_per_episode()                    // 7.7a (Seiton)
 11. stable_sort by ItemState::priority()        // Selected, Blank, DiscardedNormal, DiscardedInactive, DiscardedHidden
```

Passes 7-8: "Preferences have lower priority, so we need to handle other filters first in order to avoid discarding items that we actually want" (`T1` comment). When `filters_enabled` is false steps 7 and 8 are skipped entirely, so nothing is ever `Selected`; the archive step still runs.

### 7.3 Identification contract (replaces Taiga Anitomy + `Meow.Identify`)

`ReleaseIdentifier::identify(parsed, ctx) -> Option<Identification>`, implemented in `seiton-matching` by reusing the scanner matcher (recon sections 2.4-2.9, 2.11) with these specifics:

- **Input**: a synthetic local file with `parsed_data = parsed`, empty `parsed_folder_data`, name = torrent title.
- **Candidate pool**: (a) every entry in the user's list (any status), (b) plus cached anime whose status is RELEASING or NOT_YET_RELEASED or that started within the last 2 seasons, so the "Discard not-in-list" preset (deactivate) can still label airing shows the user has not added (Taiga's `anime::db` contains everything cached from seasons/search). Configurable `torrents.identify.include_cached_airing` (default true). One-hop relations of pool members are added as candidates as the scanner does (sequel/prequel handling for "2nd Season" naming).
- **Title variations and scoring**: identical to the scanner's `GetTitleVariations()` + matcher (normalization, season/part signals, Sorensen-Dice `EfficientDice`, thresholds from recon 2.9) minus folder-derived variations.
- **Validation after a candidate is chosen** (`T1:track/recognition_validate.cpp:ValidateOptions`, all four match options were `true` for feeds: `allow_sequels`, `check_airing_date`, `check_anime_type`, `check_episode_number`):
  1. *Airing date*: reject when the candidate has a start date and has not aired yet (start date after local today + 1 day of slack).
  2. *Anime type*: reject when any `parsed.anime_type` is invalid (7.4 invalid set).
  3. *Episode number*: if the release has no episode numbers: accept when the media has exactly 1 episode; accept when the release has no file extension (batch); else fall through. If `0 < high <= media.episode_count` accept. Else if `allow_sequels` and the mapping provider can redirect the (absolute/out-of-range) range to another season of the same franchise (Seanime `MediaTreeAnalysis` + `MappingProvider` offset, e.g. "Oshi no Ko - 16" -> season 2 episode 3), replace `media_id` and `episode` with the destination and accept. Else if the media's episode count is unknown (0) accept ("anything goes"). Else reject.
  4. If validation rejects the best candidate, try the next best candidate; none left -> unidentified.
- **Output**: `Identification { media_id, episode: Option<(u32,u32)> (relative, after redirect), confidence: f32, redirected: bool }`.
- **Cache**: memoize by `(title string, pool version)` in an LRU of 4096 entries; invalidate when the list changes.
- **Failure mode**: if no list/cached anime exist (fresh install) every item is unidentified; file-based filter elements still work; the list groups items by parsed title under "Anime"/"Other".

Acceptance fixtures for this contract (section 22.3): Frieren `[SubsPlease] Sousou no Frieren - 12 (1080p) [ABCD1234].mkv`; `[Erai-raws] Oshi no Ko 2nd Season - 03 [720p][Multiple Subtitle] [ENG][FRE]` -> Oshi no Ko S2 (150672) ep 3; `[SubsPlease] Oshi no Ko - 16 (1080p)` -> absolute redirect to S2 ep 3 (offset 13); a batch `[Judas] Sousou no Frieren (Season 1) [1080p][HEVC x265 10bit][Multi-Subs] (Batch)`; a creditless `[Group] Show - NCOP1 (1080p).mkv` -> unidentified/Other.

### 7.4 Categorization (`T1:track/feed.cpp:GetTorrentCategory`)

```rust
fn categorize(item: &TorrentItem, p: &ParsedRelease) -> TorrentCategory {
    // 1. respect earlier categorization (AniDex " Batch " marker)
    if let Some(c) = item.hint_category { if c != Anime { return c; } }
    // 2. respect the feed's own categorization (case-sensitive substring, as Taiga InStr default)
    if item.feed_category.contains("Batch") { return Batch; }
    // 3. batch keywords: any volume number, or release_information containing (case-insensitive equality) "Batch"
    if !p.volume_numbers.is_empty() || p.release_information.iter().any(|r| r.eq_ignore_ascii_case("batch")) { return Batch; }
    //    D-5: also "Complete" when there is no single episode number:  release_information has "COMPLETE" && p.episode_numbers.len() != 1
    // 4. invalid anime type (OP/ED/NCOP/NCED/OPED/OPENING/ENDING/PREVIEW/PV/CM/SPOT/LOGO/MENU) => Other
    if p.anime_type.iter().any(is_invalid_anime_type) { return Other; }
    // 5. episode range => Batch
    if p.is_episode_range() { return Batch; }
    // 6. a file extension that is present but not a valid video extension => Other
    if !p.file_extension.is_empty() && !is_valid_video_extension(&p.file_extension) { return Other; }
    Anime
}
```
`is_valid_video_extension`: length 1..=4 and (case-insensitive) in `3GP AVI DIVX FLV M2TS MKV MOV MP4 MPG OGM RM RMVB TS WEBM WMV` (habari file-extension table; Anitomy's list differs slightly by `M2TS/TS`). Audio extensions (`aac aiff flac m4a mka mp3 ogg wav wma`) fall in the "not valid video" branch -> Other. UI regrouping in 9.3: items with no identified anime and an empty parsed title are shown in "Other" with the raw title, regardless of `category`.

### 7.5 New-episode marking (`FeedFilterManager::MarkNewEpisodes`)

For every item with an identified anime: `new_episode = episode_high > anime.last_watched`. Used only for row styling (accent color in the Episode column) and the "new" hints in notifications; it does NOT change state. For batches/ranges `episode_high` = last number of the range.

### 7.6 Released-episode hint (P2, `SetLastAiredEpisodeNumber`)

When an item is identified and `is_valid_episode_number(high, media.episode_count)` (`high >= 0 && !(count valid && high > count)`) call `Store::note_released_episode(media_id, high)` which raises a persisted `max_released_episode` hint if greater. Consumers: schedule/dashboard "new episode released" estimates and the availability monitor (12.7). Not required for P0 correctness.

### 7.7 Archive filter (`FeedFilterManager::FilterArchived`)

After both filter passes: for each item not discarded, if `archive.contains(item.title)` (exact, case-sensitive title match) OR (`item.info_hash` and `archive.contains_hash(hash)` (D-15)) set `state = DiscardedNormal` (never Hide; archived items stay visible but unchecked). Because this runs after filters, an archived item that a Select filter had marked becomes discarded. Archive-discard bypasses `option` (Deactivate/Hide are filter-only).

### 7.7a One selected release per episode (Seiton, #129)

Taiga's weak prefer filters (8.7) only compare releases of the same group, so several groups' releases of one episode can all stay `Selected`. After the archive step, Selected items are grouped by (media id, else lowercased parsed title; `episode_range()`). Per group the item matching the most enabled prefer filters stays `Selected` (`prefer_score`: same scope rule as 8.7, so "Prefer high-resolution files" and "Prefer new versions" keep their intent across groups), then the one with the most seeders (unknown seeders count as fewest), and feed order breaks ties; the rest become `Blank` (unchecked, not discarded), with the trace note "Another release of this episode is selected". Items without an episode number (`episode_range().1 == 0`) are not grouped. The key is the exact range, so a batch (`01-12`) only groups with releases of the same range, never with a single episode it covers. An identified item and an unidentified one never share a key. Session marks (7.8) still apply afterwards, so the user can check a second release by hand.

### 7.8 Re-examination triggers

Re-run steps 1-11 over the current raw items (no network) when: filters, filter enabled flag or presets change; the anime list or watched progress changes (marks refresh: MarkNewEpisodes, `my_status`, `last_watched`, `is_episode_available`); library index changes (episode availability); archive changes via Clear; identification cache invalidates. Keep user marks: after re-examine, restore session marks (`Mark` overrides) for items whose `ItemKey` survives; new state computed by filters is the default.

---

## 8. Filter engine (TOR-03, TOR-04, TOR-10)

Ports `T1:track/feed_filter.{h,cpp}`, `feed_filter_manager.{h,cpp}`, `feed_filter_util.{h,cpp}`. This section is normative for behaviour including quirks; tests in 22.1 encode them.

### 8.1 Concepts

A **filter** is `{name, enabled, action, match_mode, option, anime_ids, conditions[]}`. Filters live in an ordered list (`position`), evaluated in list order. A **condition** is `{element, operator, value}`. An item is tested against a filter's conditions by `match_mode`: `All` (logical AND, empty condition list = true) or `Any` (logical OR, empty list = false). If `anime_ids` is non-empty the filter only applies to items whose identified `media_id` is in that set (unidentified items never match a scoped filter).

Empty condition lists: the editor refuses to save a filter with zero conditions (10.4), but imported/legacy data can contain them; `All` + empty = matches everything, `Any` + empty = matches nothing. Do not special-case.

### 8.2 Actions and options

| Action (enum, shortcode) | UI label (`TranslateAction`) | Effect when the filter applies |
|---|---|---|
| Discard (0, `discard`) | "Discard matched items" | matched item -> `Discard(option)`, regardless of its previous state (overrides Selected). |
| Select (1, `select`) | "Select matched items" | matched item -> `Selected` (only if not already discarded; discarded items are skipped up front). |
| Prefer (2, `prefer`) | "Prefer matched items to similar ones" | see 8.7 (strong or weak). |

`option` (shown only for Discard and Prefer; for Select it is forced to Default, `ChangeAction`): 

| Option (enum, shortcode) | UI label (`TranslateOption`) | State given by `Discard(option)` |
|---|---|---|
| Default (0, `default`) | "Default" | `DiscardedNormal`: shown, unchecked |
| Deactivate (1, `deactivate`) | "Deactivate discarded items" | `DiscardedInactive`: shown, unchecked, grey text |
| Hide (2, `hide`) | "Hide discarded items" | `DiscardedHidden`: not listed at all |

Unknown option values map to Default (`FeedItem::Discard` `default:` branch).

`match_mode` labels (`TranslateMatching`): All = "All conditions", Any = "Any condition".

### 8.3 Elements

`Element` order below is the enum order (also the order of the element combo in the condition editor). "Value getter" defines the string on the left side of the comparison (the "element string"). `anime` = the anime looked up by `item.media_id` (may be absent). Numbers are formatted as plain decimal integers.

| # | Element | Shortcode | UI label (`TranslateElement`) | Value getter | Class |
|---|---|---|---|---|---|
| 0 | MetaId | `meta_id` | Anime ID | `anime.id` else `0` | number |
| 1 | MetaStatus | `meta_status` | Anime airing status | `SeriesStatus` as int (3.2), Unknown(0) when no anime | number |
| 2 | MetaType | `meta_type` | Anime type | `SeriesType` as int, Unknown(0) when none | number |
| 3 | MetaEpisodes | `meta_episodes` | Anime episode count | `anime.episode_count` (`-1` if unknown; `""` when no anime) | number |
| 4 | MetaDateStart | `meta_date_start` | Anime date started | `anime.date_start` as `YYYY-MM-DD` zero-padded (`0000-00-00` style for unknown parts; `""` when no anime) | text |
| 5 | MetaDateEnd | `meta_date_end` | Anime date ended | same with `date_end` | text |
| 6 | UserNotes | `user_tags` (sic, historical) | Anime notes | `anime.notes` else `""` | text |
| 7 | UserStatus | `user_status` | Anime watching status | `MyStatus` as int, `NotInList(0)` when no anime | number |
| 8 | LocalEpisodeAvailable | `local_episode_available` | Episode availability | `"1"` if `anime.is_episode_available(episode_high)` else `"0"`; `""` when no anime | bool-number |
| 9 | EpisodeTitle | `episode_title` | Episode title | **parsed anime title** (`parsed.title`), NOT the episode name (Taiga naming quirk, ported) | text |
| 10 | EpisodeNumber | `episode_number` | Episode number | if the release has no episode numbers (first number is 0 or list empty): `anime.episode_count` (`""` when no anime); else `episode_high` | number |
| 11 | EpisodeVersion | `episode_version` | Episode version | `parsed.release_version` (default 1) | number |
| 12 | EpisodeGroup | `episode_group` | Episode fansub group | `parsed.release_group` | text |
| 13 | EpisodeVideoResolution | `episode_video_resolution` | Episode video resolution | `parsed.video_resolution` (raw) | resolution |
| 14 | EpisodeVideoType | `episode_video_type` | Episode video type | `parsed.video_terms` joined by single spaces | text |
| 15 | FileTitle | `file_title` | File name | `item.title` (raw torrent title) | text |
| 16 | FileCategory | `file_category` | File category | `"Anime"`, `"Batch"` or `"Other"` (item category) | text |
| 17 | FileDescription | `file_description` | File description | tidied description (5.5) | text |
| 18 | FileLink | `file_link` | File link | `item.link` | text |
| 19 | FileSize | `file_size` | File size | `item.size` in bytes (`0` when unknown) | size |
| 20 | Seeders | `seeders` | Seeders | `item.seeders` (`""` when unknown); Seiton (#165) | number |
| 21 | Source | `source` | Source | `item.source_id` (`nyaa`, `animetosho`, ...); Seiton (#165) | text |

Seeders and Source are Seiton additions (D-44): Taiga cannot read filters that use them. A condition on Seeders is **false whenever the seeder count is unknown**, whatever the operator, so "Seeders is less than 5" never skips an item whose feed reports no count.

Quirks preserved: (1) `EpisodeNumber` for releases without a number returns the anime's episode count, so `Episode number <= %watched%` is false for numberless batches unless the whole series is watched, and `Episode number = %total%` matches numberless batches (intentional Taiga trick: "the full series"). (2) `LocalEpisodeAvailable` uses `episode_high` (a range asks about its last episode); episode numbers < 1 are treated as 1 by `is_episode_available`. (3) `MetaId = 0` means "unidentified", so `Anime ID is 0` selects unidentified items (editor label "(Unknown)").

### 8.4 Operators

| Operator | Shortcode | UI label (`TranslateOperator`) |
|---|---|---|
| Equals | `equals` | is |
| NotEquals | `notequals` | is not |
| IsGreaterThan | `gt` | is greater than |
| IsGreaterThanOrEqualTo | `ge` | is greater than or equal to |
| IsLessThan | `lt` | is less than |
| IsLessThanOrEqualTo | `le` | is less than or equal to |
| BeginsWith | `beginswith` | begins with |
| EndsWith | `endswith` | ends with |
| Contains | `contains` | contains |
| NotContains | `notcontains` | does not contain |

Operators offered per element in the condition editor (`T1:ui/dlg/dlg_feed_condition.cpp:ChooseElement`):

- `[is, is not, >, >=, <, <=]`: FileSize, MetaId, EpisodeNumber, MetaDateStart, MetaDateEnd, MetaEpisodes, Seeders.
- `[is, is not]`: FileCategory, LocalEpisodeAvailable, MetaStatus, MetaType, UserStatus.
- `[is, is not, begins with, ends with, contains, does not contain]`: UserNotes, EpisodeTitle, EpisodeGroup, EpisodeVideoType, FileTitle, FileDescription, FileLink, Source.
- **All ten** (default branch; quirk): EpisodeVersion, EpisodeVideoResolution.

When the element changes in the editor the previously selected operator is kept if it exists in the new list, otherwise index 0 is selected.

### 8.5 Condition evaluation (`EvaluateCondition`)

```rust
fn evaluate(c: &Condition, item: &ExaminedItem, ctx: &EvalCtx) -> bool {
    let element = element_string(c.element, item, ctx);          // 8.3
    let value   = replace_variables(&c.value, item, ctx);        // section 20 (%watched% ...), no URL-encoding
    if c.element == Seeders && element.is_empty() { return false; }   // Seiton: unknown seeders never match
    let numeric_element = matches!(c.element, FileSize|MetaId|MetaEpisodes|MetaStatus|MetaType|UserStatus|EpisodeNumber|EpisodeVersion|LocalEpisodeAvailable|Seeders);
    let is_numeric = numeric_element && !element.is_empty() && !value.is_empty();   // issue #639: empty operands never numeric

    match c.op {
        Equals | NotEquals | Gt | Ge | Lt | Le => {
            // special elements first (these ignore is_numeric)
            if c.element == FileSize            { return apply(op, to_u64(&element), parse_size(&value)); }
            if c.element == EpisodeVideoResolution { return apply(op, resolution_height(&element), resolution_height(&value)); }
            if is_numeric {
                if matches!(op, Equals|NotEquals) && value.eq_ignore_ascii_case("True") {
                    return apply(op, atoi(&element), 1);            // "True" == TRUE == 1
                }
                return apply(op, atoi(&element), atoi(&value));
            }
            if matches!(op, Equals|NotEquals) {
                return apply(op, equals_ignore_case(&element, &value), true);   // NotEquals => !equal
            }
            // relational on text: case-insensitive compare of the first 260 UTF-16 units (wcsnicmp, MAX_PATH)
            return apply(op, cmp_ignore_case_n(&element, &value, 260), 0);
        }
        BeginsWith  => element.starts_with(&value),                  // CASE-SENSITIVE (quirk)
        EndsWith    => element.ends_with(&value),                    // CASE-SENSITIVE (quirk)
        Contains    => find_ci(&element, &value) >= 0,               // case-insensitive
        NotContains => find_ci(&element, &value) == -1,
    }
}
```
Details:

- `atoi`: C `atoi`: skip leading whitespace, optional sign, digits; anything else stops; no digits = 0. `"True"`/`"False"`: `"False"` -> 0 via atoi. `to_u64(element)` for FileSize: decimal digits else 0.
- `apply(op, a, b)` uses `==, !=, >, >=, <, <=` on the two values.
- `find_ci(hay, needle)`: returns -1 if `hay` is empty (even when `needle` is empty: quirk, so `Contains ""` on an empty element is false and `NotContains ""` is true), 0 if `needle` is empty, -1 if `hay` shorter than `needle`, else index of case-insensitive (ASCII `tolower`) substring. Rust: use `to_ascii_lowercase` on both, NOT Unicode lowercasing (Taiga `tolower(wchar)`; D-18 allows full Unicode simple case folding: keep ASCII for parity, tests use ASCII).
- `equals_ignore_case`: equal length and per-char ASCII-lowercase equality.
- Size quirk: unknown size (0) compares as 0, so `File size is less than 100 MiB` is TRUE for items with unknown size.
- The condition value is passed through the format-variable substitution (`%watched%`, `%total%`, `%title%`, ...). `replace_variables` never fails; unknown `%name%` stays literal.
- Date elements compare as text (lexicographic on `YYYY-MM-DD`), even though the editor offers `>`/`<`.

### 8.6 Applying filters to a feed (`FeedFilterManager::Filter`, `ApplyFilter`)

```rust
fn run_filters(feed: &mut [ExaminedItem], filters: &[Filter], preferences_pass: bool) {
    // (skipped entirely when settings.filter.enabled == false)
    for i in 0..feed.len() {                       // outer loop: items in feed order
        for f in filters {                         // inner loop: filters in list order
            if preferences_pass != (f.action == Prefer) { continue; }   // pass 1: non-prefer; pass 2: prefer
            apply_filter(f, feed, i, /*recursive=*/true);
        }
    }
}

fn apply_filter(f, feed, i, recursive) -> bool {          // returns "filter had an effect"
    if !f.enabled { return false; }
    if feed[i].state.is_discarded() { return false; }     // already discarded: no filter touches it again
    if !f.anime_ids.is_empty() && !feed[i].media_id.map_or(false, |m| f.anime_ids.contains(&m)) { return false; }

    let matched = match f.match_mode {
        All => f.conditions.iter().all(|c| evaluate(c, &feed[i], ctx)),   // short-circuit, empty => true
        Any => f.conditions.iter().any(|c| evaluate(c, &feed[i], ctx)),   // short-circuit, empty => false
    };
    match f.action {
        Discard => { if matched { feed[i].discard(f.option) } else { return false } }
        Select  => { if matched { feed[i].state = Selected }  else { return false } }
        Prefer  => {
            if recursive {
                if !f.anime_ids.is_empty() {                              // STRONG preference (scoped)
                    if matched { feed[i].state = Selected } else { feed[i].discard(f.option) }
                } else {                                                  // WEAK preference (unscoped)
                    if matched { if !apply_preference_filter(f, feed, i) { return false } }
                    else { return false }
                }
            } else {                                                      // sibling check (called from apply_preference_filter)
                if !matched { feed[i].discard(f.option) } else { return false }
            }
        }
    }
    trace(...); true
}
```

Consequences (all intentional; covered by tests):

1. Order matters only through the "already discarded" early exit: the first filter that discards an item wins; a later Select cannot resurrect it. A Discard filter can override an earlier Select (it discards "regardless of previous state").
2. Select on an already `Selected` item is idempotent. Two Select filters need no coordination.
3. Pass 2 (prefer) runs after ALL discard/select filters of pass 1 for ALL items. Preferences therefore see the final pass-1 states: they never touch items already discarded in pass 1, but a strong Prefer can still discard items that pass 1 marked Selected, and a weak Prefer can discard Selected siblings (see below).
4. **Strong prefer (scoped) is exclusive**: for every item of a scoped anime, a match is `Selected` and a non-match is discarded with `option`, even if no matching alternative exists. This is how the per-anime "[Fansub] <title>" filter works: other groups are discarded outright. It also *overrides a previous Select* for matched items (they are Selected either way) and *discards* Selected items that do not match.
5. **Weak prefer (unscoped)**: only acts when the current item matches; then it scans siblings (8.7) and discards those that do NOT match the filter. The matched item itself is NOT touched (it is not marked Selected). It returns whether it discarded anything.

### 8.7 Weak preference sibling scan (`ApplyPreferenceFilter`)

```rust
fn apply_preference_filter(f, feed, i) -> bool {
    // Which identity checks does the filter's own conditions already constrain?
    let mut found = { MetaId:false, EpisodeTitle:false, EpisodeNumber:false, EpisodeGroup:false };
    for c in &f.conditions { if c.element in {MetaId, EpisodeTitle, EpisodeNumber, EpisodeGroup} { found[c.element] = true } }

    let mut applied = false;
    for j in 0..feed.len() {
        if feed[j].state.is_discarded() { continue; }        // do not bother
        if same_item(&feed[j].item, &feed[i].item) { continue; }   // 5.7 equality; skips the item itself (and duplicates)

        // Is it the same title/anime?
        if !valid(feed[j].media_id) && !valid(feed[i].media_id) {          // both unidentified
            if !found[EpisodeTitle] && !eq_ignore_case(feed[j].parsed.title, feed[i].parsed.title) { continue; }
        } else {
            if !found[MetaId] && feed[j].media_id != feed[i].media_id { continue; }
        }
        // Is it the same episode?
        if !found[EpisodeNumber] && feed[j].parsed.episode_range() != feed[i].parsed.episode_range() { continue; }
        // Is it from the same fansub group?
        if !found[EpisodeGroup] && !eq_ignore_case(feed[j].parsed.release_group, feed[i].parsed.release_group) { continue; }

        applied |= apply_filter(f, feed, j, /*recursive=*/false);
    }
    applied
}
```
`valid(id)` = `Some(id > 0)`. `episode_range()` compares `(first, last)` tuples of parsed numbers (`(0,0)` for none). Case-insensitivity uses ASCII `tolower` (`IsEqual`). Note the identity checks use the *parsed* episode range, not the redirected/relative one.

Worked example ("Prefer high-resolution files": Prefer/Any, `resolution = 1080p`): feed has same-show same-episode same-group items A (1080p), B (720p), C (480p). Pass 2 visits A: matches -> scan siblings B, C (same anime, episode, group): `apply_filter(f, B, recursive=false)`: B does not match -> discard(Default). Same for C. Visiting B (already discarded) and C are no-ops. If only B and C exist (no 1080p): visiting B -> not matched -> `return false` (no effect); nothing is discarded. Weak prefer therefore never removes the *last* candidate.

### 8.8 Serialization, import and export

> **Seiton does not import filters (#153).** Only the export half of this section is implemented: Seiton XML, Seiton JSON and the share string. The import rules below are kept as reference only.

**Storage** is relational (4.1). **Shortcodes** for element/operator/action/match/option are the strings in the tables above (`GetShortcodeFromIndex`/`GetIndexFromShortcode`, case-insensitive on read; unknown shortcode = `-1` cast to enum: Seiton MUST reject the filter with a warning instead of storing an invalid enum, D-19).

**Filter XML** (Taiga `settings.xml` `rss/torrent/filter` and export payload): 

```xml
<item action="prefer" match="all" option="default" enabled="true" name="[Fansub] Example">
  <anime id="154587"/>
  <condition element="episode_group" operator="equals" value="SubsPlease"/>
  <condition element="episode_video_resolution" operator="equals" value="1080p"/>
</item>
```
Attributes on read: `enabled` via `as_bool` (`true/1/yes/on` truthy; missing = false in Taiga! D-20: Seiton treats a missing `enabled` as true), `match`/`action`/`option` shortcodes, `name`. `<anime id>` ints. Element order preserved. Unknown extra attributes ignored. Seiton export wraps items in `<filters version="1" service="anilist">...</filters>`; import accepts either the wrapped form or a bare sequence of `<item>` fragments (Taiga's export was a document with several root `<item>` nodes; wrap in a synthetic root before parsing).

**AniList id handling on import (D-21):** Taiga anime ids are MyAnimeList ids (or Kitsu ids), not AniList ids. If the file lacks `service="anilist"`, all `<anime id>` entries are dropped and `meta_id` condition values are kept only if the user confirms (dialog: "N filters reference anime by MyAnimeList ID. They will be imported without anime restrictions." with Continue/Cancel); the warning text is shown after import. Filters that become unscoped Prefer filters would change semantics from strong to weak, so imported filters that had `action=prefer` and lost their anime scope are imported **disabled** and flagged.

**Share string** ("Export filters..."/"Import filters...", `T1:base/crypto.cpp:StringCoder`): Seiton keeps it for interoperability with Taiga users: 

```
bytes = "TAI" | 0x01 | u16le(len(meta)) | meta | u16le(len(zdata)) | u16le(len(xml)) | zdata
zdata = zlib_compress(xml_utf8)         // zlib format (compress()), not raw deflate
text  = base64(bytes)                    // standard alphabet with padding
meta  = app version string ("Seiton 0.1.0" for Seiton, "1.x.y" for Taiga)
```
Decode fails (and shows the error text) if: input empty, decoded length < 3+1+2+2+2, magic != "TAI", version != 1, sizes are 0, inflate fails or inflated length != declared. Limits: u16 sizes cap the XML at 65535 bytes; on encode exceeding that, Seiton ALSO offers "Save to file..." (plain XML/JSON, D-22). Dialog texts (verbatim): Export: title "Export Filters", info "Copy the text below and share it with other people:". Import: title "Import Filters", info "Enter encoded text below:". Import failure (error dialog titled "Import Filters"): "Could not parse the filter string. It may be missing characters, or encoded with an incompatible version of the application." Import REPLACES the working list (`Import(..., filters)` clears first), applied only on OK of the settings dialog. Seiton MAY offer "Replace" vs "Append" (P2; default Replace as Taiga).

**Seiton JSON** (native file export/import, versioned):
```json
{"version":1,"service":"anilist","filters":[{"name":"...","enabled":true,"action":"prefer","match":"all","option":"default","anime":[154587],"conditions":[{"element":"episode_group","operator":"equals","value":"SubsPlease"}]}]}
```

### 8.9 Decision trace ("Why?")

Taiga's debug mode prepended `[check/cross] <translated conditions> -- ` to the item's description and coloured rows (red = discarded, green = selected). Seiton replaces this with a non-destructive trace: `ExaminedItem.trace: Vec<FilterTrace{filter_id, filter_name, action, matched, resulting_state, note}>` recorded only when `debug_trace` is on or the user opens "Why is this item selected/discarded?" (context menu, recomputes on demand for that item). Archive discards add `FilterTrace{note:"Archived"}` (`T1` text `"[x] Archived -- "`). Condition text for traces uses `TranslateCondition`: `{element label} {operator label} "{value text}"` where value text (`TranslateValue`) is: MetaId: `"(?)"` when empty; else `"<id> (<preferred title>)"` or `"<id> (?)"` when the anime is unknown; UserStatus/MetaStatus/MetaType: the translated enum label (labels below); anything else: the raw value, or `"(empty)"` when empty. In "Any" mode only the first matching condition is reported; in "All" mode the first failing condition is reported.

**Decision** (Seiton, #165): independent of the trace, every item records what last decided its state in `ExaminedItem.decision`: `Filter{id, name}` (the filter whose `apply_filter` last had an effect, sibling discards of a weak prefer included), `Archived` (7.7), `OtherRelease` (7.7a) or `Marked` (7.8); `None` when no filter matched. It is cheap enough to keep always, so the Feed and the automatic downloads summary (8.11.4) can say why an item was skipped without re-running the filters. `automatic::reason_label` turns it into short words: the default discard filters are recognised by their conditions ("Dropped", "Not in your list", "Already watched or have", "Bad video keywords"; also "Completed", "On hold"), other filters show their name, and `None` reads "No filter selected it".

Enum labels (`ui/translate`): `MyStatus`: Not in list / Currently watching / Completed / On hold / Dropped / Plan to watch. `SeriesStatus`: Unknown / Currently airing / Finished airing / Not yet aired. `SeriesType`: Unknown / TV / OVA / Movie / Special / ONA / Music. (Seiton may localize these but the stored values are the integers.)

### 8.10 Presets and helper APIs

**Presets** (`T1:track/feed_filter_manager.cpp:InitializePresets`), copied verbatim. `Default?` = `is_default` (auto-installed). `NotInList=0, Watching=1, PlanToWatch=5, Dropped=4`, `Airing=2`.

| # | Name | Description (shown in wizard) | Action | Match | Option | Default? | Conditions (element, operator, value) |
|---|---|---|---|---|---|---|---|
| 1 | `(Custom)` | Lets you create a custom filter from scratch | Discard | All | Default | no | none |
| 2 | `[Fansub] Anime` | Lets you choose a fansub group for one or more anime | Prefer | All | Default | no | `episode_group` `equals` `TaigaSubs (change this)` |
| 3 | `Discard bad video keywords` | Discards everything that is AVI, DIVX, LQ, RMVB, SD, WMV or XVID | Discard | Any | Default | no | `episode_video_type` `contains` `AVI`; `...` `DIVX`; `...` `LQ`; `...` `RMVB`; `...` `SD`; `...` `WMV`; `...` `XVID` |
| 4 | `Prefer new versions` | Prefers v2 files and above when there are earlier releases of the same episode as well | Prefer | Any | Default | no | `episode_version` `gt` `1` |
| 5 | `Select currently watching` | Selects files that belong to anime that you're currently watching | Select | Any | Default | **yes** | `user_status` `equals` `1` |
| 6 | `Select airing anime in plan to watch` | Selects files that belong to an airing anime that you're planning to watch | Select | All | Default | **yes** | `meta_status` `equals` `2`; `user_status` `equals` `5` |
| 7 | `Discard dropped` | Discards files that belong to anime that you've dropped watching | Discard | All | Default | **yes** | `user_status` `equals` `4` |
| 8 | `Discard and deactivate not-in-list anime` | Discards files that do not belong to any anime in your list | Discard | Any | **Deactivate** | **yes** | `user_status` `equals` `0` |
| 9 | `Discard watched and available episodes` | Discards episodes you've already watched or downloaded | Discard | Any | Default | **yes** | `episode_number` `le` `%watched%`; `local_episode_available` `equals` `True` |
| 10 | `Prefer high-resolution files` | Prefers 1080p files when there are other files of the same episode as well | Prefer | Any | Default | **yes** | `episode_video_resolution` `equals` `1080p` |

All presets are `enabled = true` and have empty `anime_ids`. Default install order (`AddPresets`: only when the filter list is empty): presets 5, 6, 7, 8, 9, 10 in that order. Seiton installs them on first use of the feature and on "Reset filters"; a user who deletes all filters and reopens gets them again only via Reset (Taiga re-adds when the loaded list is empty at startup: `Settings::ReadFromXml` calls `AddPresets()`; Seiton replicates: at startup if the filter table is empty install defaults, D-23 avoids doing it after the user explicitly cleared the list by storing a `filters_initialized` flag).

Semantic notes on the defaults, useful for tests:
- (5) and (6) mark what to download; (7) discards dropped anime; (8) discards everything not on the list *and every unidentified item* (element getter yields `NotInList` when no anime) but as `Deactivate` (grey text) so it is still visible; (9) discards items at or below the watched count and items already in the library; note the `episode_number` quirk in 8.3 for batches; (10) is a weak prefer (dedupe by resolution) that runs in pass 2.
- Because filters run per item in list order and discard wins, the default order gives: Select (watching / airing planning) first, then Discard filters which override Selected for dropped/watched/available; a currently-watching anime's already-watched episode is therefore Selected by (5) then discarded by (9).

**Helper APIs** (`FeedFilterManager`, used by the UI):

```rust
/// GetFansubFilter: all group names configured for this anime, from ANY filter whose scope contains the anime.
fn fansub_groups(&self, media_id) -> Vec<String>  // for each filter with anime_ids ∋ id, for each condition with element==EpisodeGroup push condition.value; found = !is_empty()

/// SetFansubFilter(anime_id, group_name, video_resolution) -> bool
fn set_fansub_filter(&mut self, id, group: &str, resolution: &str) -> bool {
    for (idx, f) in filters.iter_mut().enumerate() {
        if !f.anime_ids.contains(&id) { continue; }
        let Some(gc) = first condition with element==EpisodeGroup else { continue };
        let rc = first condition with element==EpisodeVideoResolution;
        if f.anime_ids.len() > 1 {
            f.anime_ids.remove(id);
            if group.is_empty() { save; return true; } else { break; }      // fall through to create a new one
        } else {
            if group.is_empty() { filters.remove(idx); }
            else {
                gc.value = group;
                if !resolution.is_empty() { if let Some(rc) { rc.value = resolution } else { f.conditions.push(VideoResolution, Equals, resolution) } }
            }
            save; return true;
        }
    }
    if group.is_empty() { return false; }
    let anime = lookup(id)?;   // false if unknown
    filters.push(Filter{ name: format!("[Fansub] {}", anime.preferred_title), enabled:true, action:Prefer, match:All, option:Default,
                         conditions: [EpisodeGroup Equals group] + [EpisodeVideoResolution Equals resolution if non-empty], anime_ids:[id] });
    save; true
}

/// AddDiscardFilter(anime_id): name `Discard "{preferred title}"`, Discard, All, Default, enabled, one condition MetaId Equals <id>, no anime scope.
fn add_discard_filter(&mut self, id) -> bool   // false if anime unknown. D-16: no-op if an equal filter already exists.
```
Multiple "[Fansub]" filters: `GetFansubFilter` returns all groups; UI shows "Fansub group preference: "A" or "B" (Change)" (`T1:ui/dlg/dlg_anime_info_page.cpp:RefreshFansubPreference`, joined with ` or `, quoted, "None" when empty). Clicking "(Change)": if more than one group is configured, open Settings > Torrents > Filters (the list) instead; else open an input dialog titled with the anime title, info "Please enter your fansub group preference for this title:", prefilled with the joined group text; on OK with a different text call `set_fansub_filter(id, text, "")` and refresh. (Empty text removes the preference.)

**Settings-page default name:** when the add-filter wizard finishes with an empty name, the name becomes `"New Filter"` (`CreateNameFromConditions` is a TODO returning that literal).

### 8.11 Automatic downloads (Seiton, #165)

The filter list is the one place that says what the user wants. **Automatic downloads** (`settings.automatic.enabled`, off for new installs) downloads what it selects without a click. It replaces Taiga's "When there are new torrents: Download immediately" (`new_action`, folded in on load, 4.2) and, from a later change in #165, the Seanime auto-downloader (13). Pure logic: `crates/torrent/src/automatic.rs`; service: `service/automatic.rs`.

#### 8.11.1 After every check

After every successful latest check, manual ("Check now") or automatic (17), the examined feed with the session marks applied (7.8) goes through `automatic::plan`. A checked item is a selected one. With automatic downloads off, nothing is downloaded: automatic checks notify as before (18.1) and a summary is still stored (8.11.4).

For each `Selected` item, in feed order:

1. **Held** (`held_reason`), and stays in the feed as it is, when:
   - the torrent client already has its info hash (the client's list, read once per check; an unreachable client gives an empty set) -> "Already in your torrent client";
   - it is identified with an episode range `(lo, hi)`, `hi > 0`, and `hi <= progress` -> "Already watched" (also when the user turned off "Discard watched and available episodes": automatic downloads never fetch watched episodes);
   - every episode `max(lo,1)..=hi` is in the library (ranges up to 500 episodes) -> "Already in your library";
   - a download that is queued, being added or handed off (any origin, manual and auto-downloader ones included, #37) covers the whole range -> "Already downloading";
   - another selected item of the same `(anime, range)` or the same info hash was picked earlier in this check -> "Another release picked".
2. Otherwise, with `wait_minutes == 0`, or when the item is unidentified or has no episode number: **download** it now (origin `filter_auto`, destination from the download location settings, 14.3; queue order 14.1).
3. Otherwise **wait** (8.11.2).

Unidentified items only reach this point when a user filter selects them (the default "Discard and deactivate not-in-list anime" skips them); they are deduplicated by hash and by the archive (7.7), which holds them once handed off.

#### 8.11.2 Wait for a better release

`wait_minutes > 0` (Settings: "Don't wait", 15 min, 30 min, 1, 2 or 6 hours): the first selected release of an `(anime, range)` is stored in `auto_waiting` with `due_at = now + wait_minutes * 60` instead of being downloaded. Later checks compare each selected release of that episode by **rank** = (prefer filters it matches, `prefer_score` as in 7.7a; then seeders, unknown lowest): a higher rank replaces the stored release (`Upgrade`), keeping `due_at`. The same release, or a worse one, changes nothing.

Due releases (`due_at <= now`, or every waiting release once `wait_minutes` is set back to 0) are handled after each check and, between checks, by the service loop at their due time (`next_wake` includes the earliest `due_at` while automatic downloads are on; no fetch). Each is checked again with `held_reason` (the user may have watched it or downloaded another copy meanwhile): held releases are dropped, the others downloaded. The stored item is downloaded even when it has left the feed. Waiting releases stay while automatic downloads are off and are handled once they are on again.

User actions (Downloads tab): **Download now** (drop the row, download the stored release) and **Skip** (drop the row and archive the release as `discarded`, so the next check skips it).

This replaces the auto-downloader's profile delay and skip-delay score (13.8). It is deliberately simpler: one global wait, always taken, and the best release by the user's own prefer filters.

#### 8.11.3 Group searches

With `group_searches` on (default) and a source whose `search_url` contains `%title%`, each check also searches that source for the release groups named in filters (`group_queries`): for every enabled select or prefer filter, each `EpisodeGroup equals X` condition gives `"X {resolution}"` when the same filter also has `EpisodeVideoResolution equals {resolution}`, else `"X"`. Values with `%` and the preset placeholder "(change this)" are left out; duplicates are compared case-insensitively; at most 8 searches, 0.5 s apart (as 13.4). Results not already in the latest feed (by item key) are appended to it with `extra["seiton:via_search"] = query`, so they are examined, filtered, shown in the Feed and planned like the rest. A failed search is logged and skipped. This brings over the auto-downloader's per-group searches (13.4 d) without its rules: releases of a followed group that have already left the newest page are still found.

#### 8.11.4 Check summary

Every successful check stores a `CheckSummary` (kv `torrent.last_check`): time, whether automatic downloads were on, items looked at, searches run, downloaded episodes ("Title · 19"), waiting episodes with their due time, and skipped items counted by reason (8.9 `reason_label` for unselected items, the 8.11.1 held reasons for selected ones), most first. Due releases downloaded later are moved from waiting to downloaded in the stored summary. The Torrents page status card reads it (`last_check()`, `waiting()`, event `AutomaticChanged`).

#### 8.11.5 Where the user sees it

Every place shows times as clock times ("14:05", "Mon 14:05", "Oct 21 14:05"), never a ticking countdown, so nothing redraws on a timer (D-49).

- **Torrents header, status card** (above the source/Check now row): the **Automatic downloads** switch (turning it on here or with the setup card's **Turn on** also runs Check now, so what the Feed said would download does) with one line on what it means ("On: episodes your filters select download on their own." / "Off: episodes your filters select are only checked in the feed."); on the right the last check ("Last check 14:00 · 2 downloading · 1 waiting · 48 skipped", or "nothing new", "Checking now...", "Not checked yet"), then one line, first that applies: offline "Waiting for a connection"; on with background checks off "Background checks are off: only Check now downloads" (opens Settings > Torrents > Automatic downloads); on with the API client unreachable "{client} is not reachable: downloads wait for it"; else "Next check {time}". **Details** opens the stored summary item by item (Downloading, Waiting for a better release with times, Skipped by reason with counts, group searches run) with a link to the settings.
- **Feed setup card** ("Download new episodes automatically"), at the top of the Feed while automatic downloads are off and the card was not closed: what happens by default, the client state, "N torrents in the feed right now would download" (the verdicts computed as if on), and **Turn on**, **Review filters** (Settings > Torrents > Automatic downloads), **Not now** (session `automatic_intro_dismissed`; turning the switch either way also closes it).
- **Feed verdict column** "Status" (168 px, before the row actions; `automatic::verdicts`, recomputed in the app when the feed, downloads, waiting releases, filters or settings change): **Will download** (on) / **Selected** (off), **Waiting until {time}** (the stored release of an episode), a held reason in muted text (8.11.1, without the client check: the UI does not ask the client), or the skip reason (`reason_label`) in faint text. Selected releases of an episode that is already waiting read "Another release picked".
- **Feed quick views** next to the search field: **All**, **Will download (N)** / **Selected (N)**, **Skipped (N)** (everything that does not download); kept in the session (`feed_view`). Empty views say why ("Nothing to download: no new episode in this feed passes your filters. Skipped shows why.").
- **"Why?" dialog** (row menu; the item reads "Why will this download?", "Why is this selected?", "Why is this waiting?", "Why won't this download?" or "Why was this skipped?"): the verdict in one plain sentence, then the filter trace under "Filters, top to bottom".
- **Downloads tab**: a **Waiting for a better release** group first (title "Title · 19", "Best so far: {torrent} · N seeders", **Download now**, **Skip**, pill "Until {time}"); every download names who started it: **Automatic**, **You, from the feed**, **You, from search**, **Auto-downloader rule**.
- **Settings > Torrents > Automatic downloads** (first tab, 11.0).

---

## 9. Torrents page UI (TOR-05)

Ports `T1:ui/dlg/dlg_torrent.cpp` (+ `resource.rc` IDD_TORRENT), restyled per `docs/recon/zeron_design.md` (inset card page, hairline borders, Zeron Dark tokens, Geist 13 px body, 150 ms hover fades, thin auto-fading scrollbars, virtualized list). Sidebar item **Torrents** (icon: Solar "rss"/"download" outline, `rss_feed` in Taiga), after Library; View menu radio "Torrents"; `F5` on this page = "Check new torrents"; `Ctrl+F`/`F3` focuses the global search box whose cue text is `Search for torrents` on this page (Enter runs a feed search, 9.6).

### 9.1 Layout

```
+-- content card ------------------------------------------------------------------------------+
| [Check new torrents [12:34]] | [Download marked torrents] [Discard marked] | [Settings]   nyaa.si · checked 3 min ago |
+--------------------------------------------------------------------------------------------------+
| (search chip: Results for "frieren" [x])                       (offline / stale chip when applicable) |
| header: [ ] Anime title | Episode | Group | Size | Video | S | L | D | Description | Filename | Release date |
| v Anime (14)                                                                                      |
|   [x] (dot) Sousou no Frieren        12   SubsPlease   1.4 GiB  1080p x264 AAC   152 3 941 ... |
|   [ ] (dot) Oshi no Ko                3v2 Erai-raws    ...                                       |
| v Batch (2)                                                                                       |
| v Other (5)                                                                                       |
+--------------------------------------------------------------------------------------------------+
| status bar (NAV-06): "There are new torrents available!" / "Marked 3 torrents."                 |
```

- Toolbar (16 px icons + text, `T1:ui/dlg/dlg_torrent.cpp:OnInitDialog`): 100 **Check new torrents** (refresh icon; text becomes `Check new torrents [MM:SS]` or `[HH:MM:SS]` while auto-check is on and interval > 0, showing time until the next automatic check; `ToTimeString`: hours only when > 0, all parts zero-padded to 2), separator, 101 **Download marked torrents** (download icon), 102 discard button (cross icon; Taiga label "Discard all" but it discards only *marked* rows; Seiton label **Discard marked**, D-24), separator, 103 **Settings** (opens Settings > Torrents > Discovery).
- Ctrl+click on "Check new torrents" = "reload cached feed": load snapshot, re-examine, show; no network (`T1` `VK_CONTROL` branch: if `feed.channel.link` empty use the configured discovery source; `feed.Load()`; `ExamineData`; `RefreshList`). Also clears the search box.
- Input enable/disable: while a feed check or torrent download HTTP request is in flight, buttons 100 and 102 and the list are disabled (`EnableInput(false)`); button 101 (Download) stays enabled but queued.
- The header chip shows the active source name, the snapshot age ("checked 3 min ago" or "cached, checked 2 h ago") and, when the last attempt failed, a warning icon with the error text in a tooltip. Offline chip per DATA-09.
- Column header: click to sort; a small caret shows direction. Header context menu (P2): show/hide columns. Column widths persist in `session.json`.
- Seiton (#165): the automatic downloads status card sits above the toolbar, the Feed has quick views and a verdict column "Status", and the header shows "feed from 14:00" instead of a countdown (8.11.5). Discard reads **Skip** everywhere in the UI (D-48).

### 9.2 Grouping and ordering

Groups = `TorrentCategory` in fixed order **Anime (0), Batch (1), Other (2)`, each collapsible (header shows `Name (count)`). Row category = `item.category`, except: an item with no identified anime and an empty parsed title is forced into **Other** and displays the raw torrent title (`RefreshList`). Items with state `DiscardedHidden` are not listed at all (not even under a "Show hidden" toggle in Taiga; Seiton adds a "Show hidden (N)" footer link, P2, default off).

Initial row order inside a group = feed order after the state stable sort of 7.2 (Selected first, Blank, DiscardedNormal, DiscardedInactive). Clicking a column header re-sorts within groups (state priority is then ignored). First click direction: **descending** for Episode, Size, S, L, D, Release date; **ascending** for the others; clicking the same header toggles. Sort types: Episode (episode range compare: by first number, then last), Size (bytes), S/L/D (numbers, missing = -1), Release date (parsed `pub_date`, missing oldest), default text (case-insensitive ordinal).

### 9.3 Columns and cell contents (`RefreshList`)

| # | Column | Width (px @100%) | Align | Content |
|---|---|---|---|---|
| 0 | **Anime title** | 240 | left | Row icon = airing status of the matched anime (unknown/airing/finished/not-yet-aired glyph; unknown when unmatched). Text = matched anime's preferred title; else `parsed.title`; else (forced Other) raw title. |
| 1 | **Episode** | 60 | right | If the release has episode numbers: `episode_range` (`"3"` or `"1-12"`; `low-high` only when it is a range). Else if it has volume numbers: `"Vol. " + range`. Then, if `release_version != 1`, append `"v" + version` (applies to the volume text too). |
| 2 | **Group** | 100 | left | `parsed.release_group`. |
| 3 | **Size** | 70 | right | `format_size(size)` or empty when 0. |
| 4 | **Video** | 100 | left | `normalize_resolution(video_resolution)` then a space and `video_terms` (skipping empties): e.g. `1080p x264 10bit`. |
| 5 | **S** | 20 | right | seeders or empty (tooltip "Seeders"). |
| 6 | **L** | 20 | right | leechers (tooltip "Leechers"). |
| 7 | **D** | 20 | right | downloads (tooltip "Downloads"). |
| 8 | **Description** | 200 | left | tidied description truncated to 255 chars (`LimitText`, no ellipsis tail). |
| 9 | **Filename** | 200 | left | `parsed.file_name` + `"." + ext` when the extension is non-empty. |
| 10 | **Release date** | 190 | right | `pub_date` in local time, `YYYY-MM-DD HH:MM`; raw text if unparsable. |

After each refresh columns Episode, Group, Size, Video, S, L, D auto-size to content; Release date sizes to fit its header/content; Anime title, Description, Filename keep their widths. Users can resize; sizes persist.

Row visuals: checkbox = `state == Selected`. Text colour: `DiscardedInactive` -> muted grey for the entire row; else, if `new_episode`, the **Episode** cell uses the accent colour (Taiga: `COLOR_HIGHLIGHT` for sub-item 1) and other cells normal. Row background: none (zebra striping is off because groups are on); in debug-trace mode Selected rows tint success (green), discarded rows tint danger (red) at 10 % alpha. Tooltips (`LVS_EX_INFOTIP|LABELTIP`): full text of truncated cells; on the Anime title cell also the raw torrent title.

### 9.4 Selection, marking and download interaction

- List selection is **single-row** (`LVS_SINGLESEL`). Checkbox toggles are independent of selection.
- Checking a row sets `state = Selected`; unchecking sets `state = DiscardedNormal` (session only; the next feed check or re-examine recomputes states; the archive is NOT written by unchecking).
- **Shift+click on a checkbox** applies the new check state to every row between the previously checked row (`last_checked_item`, updated only when a row is *checked*) and the clicked row, restricted to rows in the same group, in list order (`LVN_ITEMCHANGED` handler).
- After every check change the status text is `Marked 1 torrent.` or `Marked N torrents.` where N = number of checked rows in the list.
- **Enter** and **double-click** download the selected/clicked row (`Download(item)`), whatever its check state.
- **Download marked torrents**: `Download(marked)`: all items with `state == Selected` (14.1).
- **Discard marked**: for every checked row: `state = DiscardedNormal`, uncheck, add title to the archive; archive saved once at the end. Nothing happens if no rows are checked.
- After a successful download the item becomes `DiscardedNormal`, is archived, and the list refreshes (`OnFeedDownloadSuccess` -> `RefreshList`).
- Mouse wheel over the toolbar or empty area scrolls the list.

### 9.5 Context menu (`TorrentListRightClick`, `QuickFilters` in `docs/recon/menu.xml:270-285`)

Shown on right-click or the context-menu key for the selected row (first selected row only). Enable rules from `T1:ui/menu.cpp:UpdateTorrentsList`.

| Item | Action id | Enabled when | Behaviour |
|---|---|---|---|
| **Download torrent** (default, bold) | `DownloadTorrent` | always | `Download(item)` |
| View anime information | `Info` | anime identified (`media_id > 0`) | open anime details dialog for `media_id` |
| View torrent information | `TorrentInfo` | `info_link` non-empty | open `info_link` in the default browser |
| --- | | | |
| Discard | `DiscardTorrent` | always | `state = DiscardedNormal`, uncheck row, archive title (+hash), save |
| Quick filters ▸ | (submenu) | anime identified | |
| &nbsp;&nbsp;Discard all torrents for this anime | `DiscardTorrents` | with submenu | for every row of that `media_id`: `DiscardedNormal` + uncheck (NOT archived); then `add_discard_filter(media_id)` for the **clicked row's anime** (Taiga bug: it used the last iterated row, D-17). |
| &nbsp;&nbsp;Select this fansub group for this anime | `SelectFansub` | with submenu | requires identified anime and non-empty group: for rows of that anime whose group differs (case-insensitive) or (when the clicked row has a resolution) whose raw resolution differs: `DiscardedNormal` + uncheck; then `set_fansub_filter(media_id, group, resolution)` (creates/updates the strong Prefer filter, 8.10). |
| --- | | | |
| Search for more torrents with this title | `MoreTorrents` | always | `Search(search_url, parsed.title)` (parsed title string, not the anime title), 9.6 |
| Search for anime with this title | `SearchService` | always | go to the Search page with `parsed.title` (AniList search) |

Seiton additions (P1/P2, listed so nothing is ambiguous): **Copy magnet link** / **Copy torrent link** (P1), **Why is this item selected?** (opens the trace, 8.9, P1), **Create auto-download rule...** (P1, enabled when identified; opens the rule editor pre-filled: comparison title = media romaji title, release group and resolution taken from the clicked row, destination default 14.3), **Open download page** = `info_link` alias (no). Context menu also opens on Shift+F10 and the Menu key.

### 9.6 Search (feed search) and status strings

- Search box Enter on this page (or right-click "Search for more torrents", or anime-list "Search > Custom RSS feed") runs `Search(url_template, title)`: navigate to the Torrents page, put `title` in the search box, status `Searching torrents for "{title}"...`, replace `%title%` with the encoded title (6.3), fetch and examine as a normal feed (filters and archive apply). The header shows a chip `Results for "{title}"` with a close button; closing or pressing "Check new torrents" returns to the latest feed and clears the search box (Taiga `DlgMain.edit.SetText("")`). The anime-list context menu entries **Search > Custom RSS feed** (`SearchTorrents()` with the configured search URL) and **Search > Nyaa.si** (`SearchTorrents(https://nyaa.si/?page=rss&c=1_2&f=0&q=%title%)`) exist (`docs/recon/menu.xml:192-193`).
- Auto-check does not replace a visible search list (D-25); the latest-feed snapshot is updated in the background and the chip "New results available" appears; clicking it switches to the latest view.
- Status strings (verbatim from `T1:track/feed_aggregator.cpp`, `T1:ui/ui.cpp`): `Checking new torrents via {host}...`, `Checking new torrents via {host}... ({progress})`, `There are new torrents available!`, `No new torrents found.`, `Opening magnet link for "{title}"...`, `Downloading "{title}"...`, `Downloading "{title}"... ({progress})`, `Successfully downloaded the torrent file.`, `Found magnet link for the torrent file.`, `Torrent download error: {message}`, `Searching torrents for "{title}"...`, `Marked N torrents.`/`Marked 1 torrent.`, error texts of 6.2 and 14.4.

### 9.7 Per-anime "Find torrents" drawer (P1, Seanime smart search)

Reachable from the anime details dialog (button "Torrents") and the anime-list context menu ("Find torrents..."). A right-side drawer (Zeron dialog style, 720 px) with: provider select (built-in sources that support search, default = `discovery.search_source_id`), **Smart search** switch (disabled with tooltip "This provider does not support smart search." when unsupported), query box (debounced 500 ms, empty in smart mode = provider default), episode number input (debounced 500 ms; default = first missing episode or `watched+1`), resolution select (`Any`, `1080`, `720`, `540`, `480`), **Batch** switch (default per `should_look_for_batches`, 12.5), **Best releases** switch (Nyaa: trusted only), "Search across providers" switch with extra provider multi-select (primary provider errors are fatal, secondary provider errors are ignored, 12.3). Warnings shown inline: no provider, provider lacks smart search / best release / batch support. Results table: columns Name, Size, Seeders (badge coloured: >= 20 green, >= 5 amber, else red), Date, Resolution badge, Release group, Batch badge, Best-release badge, Confirmed badge; row click toggles selection (multi-select for download). Footer: "Download N torrents" opens the download dialog (14.6: destination picker with library-path suggestions, "Smart select" for one batch torrent when the anime is finished and episodes are missing, file-selection view). Cache/refresh semantics in 12.3.

---

## 10. Filter editor, wizard and condition dialog (TOR-04)

Ports `T1:ui/dlg/dlg_feed_filter.cpp` (3-page wizard) and `dlg_feed_condition.cpp`. Both are modal dialogs (Zeron `dialog_card`, radius 16, 8 px controls). Entry points: Settings > Torrents > Filters "Add new filter..." (opens the wizard at page 0) and double-click / Enter on a filter row ("Edit Filter": opens at page 1 because the filter already has conditions).

### 10.1 Wizard shell

Title "Add New Filter" (or "Edit Filter"). Header instruction text per page. Buttons: **Back**, **Next >** (becomes **Finish** on page 2), **Cancel** (Cancel sets `filter = {}`). Back is disabled on page 0. Header texts:

- Page 0: `Choose one of the preset filters, or create a custom one`
- Page 1: `Change filter options and add conditions`
- Page 2: `Limit this filter to one or more anime title, or leave it blank to apply to all items`

Navigation: Next from page 1 requires at least one condition, else an error dialog (title = app name, icon error): main instruction `There must be at least one condition in order to create a filter.` content `You may add a condition using the Add New Condition button, or by choosing a preset from the previous page.` (button OK). Finish on page 2 stores the anime scope and closes with OK. The caller saves the filter only if `conditions` is non-empty.

### 10.2 Page 0: presets

Tile list (2 columns: Title 200 px, Details 350 px; tile size 660x40) showing only presets with `is_default == false`, in table order: (Custom), [Fansub] Anime, Discard bad video keywords, Prefer new versions (8.10). Icon by action: Discard = funnel with cross, Select = funnel with tick, Prefer = funnel with plus, and a funnel with pencil for the empty (Custom) preset. First item preselected; double-click = Next. "Next" copies the preset's filter into the working filter (a cleared filter for (Custom)), and on entering page 1 the selection is cleared. Choosing the same preset repeatedly never mutates the preset table (copy).

### 10.3 Page 1: options and conditions

Controls: **Name** text (cue `Type something to identify this filter`); condition list with columns **Element** (170), **Operator** (170), **Value** (auto width) using `TranslateElement/Operator/Value` (8.4, 8.9); toolbar (vertical, 16 px icons): `Add new condition...` (100), `Delete condition` (101, enabled when a row is selected), separator, `Move up` (103, enabled when index > 0), `Move down` (104, enabled when index < count-1); row double-click edits the condition; keys: Delete = delete, numpad `-` = move up, numpad `+` = move down. Combos: **Match** (`All conditions`, `Any condition`), **Action** (`Discard matched items`, `Select matched items`, `Prefer matched items to similar ones`), **Discard type** (label "Discard type"; `Default`, `Deactivate discarded items`, `Hide discarded items`). The Discard-type combo and its label are hidden (and reset to Default) when Action is Select; visible for Discard and Prefer. Section headers use bold font. Seiton adds live inline help under Action: for Prefer, "Scoped to specific anime this discards non-matching releases; unscoped it only removes lower-preference duplicates of the same episode" (8.6).

### 10.4 Condition dialog ("Add Condition"/"Edit Condition")

Title is "Edit Condition" when editing an existing condition (element != first, or operator != first, or value non-empty), else "Add Condition". Controls: **Element** combo listing all 20 elements in enum order with `TranslateElement` labels; **Operator** combo (contents by element, 8.4); **Value** combo whose type/contents depend on the element:

| Element | Value control (Taiga `RECREATE_COMBO`) | Stored value |
|---|---|---|
| FileCategory | dropdown-list: Anime, Batch, Other | the label text |
| FileSize | editable dropdown, presets `10 MiB`, `100 MiB`, `1 GiB` | text; a purely numeric entry gets `" MiB"` appended on OK |
| MetaId | dropdown-list: `(Unknown)` (0) then anime in the list with status Watching, OnHold or PlanToWatch (NOT Completed/Dropped/NotInList), sorted by title case-insensitively; item data = id | id as decimal |
| EpisodeTitle | editable dropdown with the same anime titles (no "(Unknown)") | text |
| MetaDateStart, MetaDateEnd | editable dropdown with today's date; cue `YYYY-MM-DD` | text |
| MetaStatus | dropdown-list: Finished airing, Currently airing, Not yet aired | 1, 2, 3 |
| MetaType | dropdown-list: TV, OVA, Movie, Special, ONA, Music | 1..6 |
| UserStatus | dropdown-list: Not in list, Currently watching, Completed, On hold, Dropped, Plan to watch | 0..5 |
| EpisodeNumber, MetaEpisodes | editable dropdown: `%watched%`, `%total%` | text |
| EpisodeVersion | editable dropdown: `2`, `3`, `4`, `0` | text |
| LocalEpisodeAvailable | dropdown-list: `False`, `True` | `False`/`True` |
| EpisodeVideoResolution | editable dropdown: `1080p`, `720p`, `480p`, `400p` | text |
| EpisodeVideoType | editable dropdown: `h264`, `x264`, `XviD` | text |
| all others | editable text | text |

Initial value on element change: index 0. Editing selects the stored value in list-type controls (MetaId falls back to `(Unknown)` in Taiga when the stored id is not in the pick list, silently rewriting on OK; Seiton MUST append the stored id as an extra entry `"<id> (<title or ?>)"` so the value is preserved, D-27). Cancel returns element `None` (nothing changes). OK writes `{element, operator, value}` (value text from the control; item data for id/enum controls). Validation: Value may be empty (allowed; evaluates per 8.5). Seiton adds value hints below the control: variables list (`%watched%`, `%total%`, more in section 20) and, for FileSize, "Sizes: KB/MB/GB are decimal, KiB/MiB/GiB are binary".

### 10.5 Page 2: anime scope

Checkbox list grouped by **watching status** (groups in order Currently watching, Completed, On hold, Dropped, Plan to watch; only the Watching group expanded initially; group headers collapsible), each row = an anime in the user's list with airing-status icon and preferred title, sorted by title. Label under the list: `Currently limited to: {titles joined ", "}` or `Currently limited to: (nothing)` (updates on every check change). Finish stores `anime_ids` = checked ids (empty = applies to all). Unlisted anime cannot be selected (Taiga requires `IsInList`).

### 10.6 Settings > Torrents > Filters list

See 11.3 (list, toolbar, import/export/reset).

---

## 11. Settings pages (SET-TOR-01..03, SET-ADV-02, DATA-07)

Zeron settings pattern (`settings/widgets.rs`: section cards with `card_row`, `toggle_switch`, `select`, `action_button`). Page group **Torrents** with tabs **Automatic downloads** (#165, first and the default), **Feeds** (was Discovery), **Downloads**, **Clients**, **Filters**. Seiton deviates from Taiga's OK/Cancel apply-all (`SettingsDialog::OnOK` -> `SetFilters` on a `feed_filters_` working copy): every value, including the filter list, saves as it changes (SET-GEN-01, FEATURES Decisions 13).

### 11.0 Automatic downloads (Seiton, #165)

Card **Automatic downloads** ("Your filters decide what is wanted; this decides whether it downloads on its own."): **Download new episodes automatically** (`automatic.enabled`), **Check for new torrents in the background** (`discovery.auto_check`), sub-row **Check every (minutes)** (10-3600, default 60; dimmed while background checks are off), sub-rows **Wait for a better release** and **Also search for groups your filters name** (dimmed while automatic downloads are off), **Notify me**. Reset puts these back (keeping `automatic.migrated`) and leaves the feeds alone.

Card **What gets downloaded**: every enabled filter as a pill (**Select**, **Prefer**, **Skip**) with its name and its sentence (`automatic::filter_sentence`, e.g. "Skip torrents when episode number is less than or equal to your progress"), selects first, then prefers, then skips, under the line "A torrent downloads when a Select filter matches and no Skip filter does; Prefer picks the best release of an episode."; then **Change what gets downloaded** > **Edit filters** (Filters tab) and **Where files go** ("{client}, into the anime's folder, else your download folder." from 14.3) > **Change** (Downloads tab).

### 11.1 Feeds, was Discovery (`IDD_SETTINGS_TORRENTS_DISCOVERY`)

Group **Sources**:
- Label "RSS feed for checking new releases:" - editable combo: presets (5.1: Nyaa, AnimeTosho, SubsPlease 1080p/720p/480p, TokyoTosho, AniDex) plus a "Custom URL..." entry; free text accepted; default `nyaa` (Taiga default was TokyoTosho `https://www.tokyotosho.info/rss.php?filter=1,11&zwnj=0`, D-2). A "Test" button (P1) fetches the feed and reports item count / first title / detected source kind.
- Label "RSS feed for searching releases for a title:" - editable combo: presets = the `search_url` of Nyaa, AnimeTosho, TokyoTosho, AniDex (`%title%` placeholder) + custom; default Nyaa (`https://nyaa.si/?page=rss&c=1_2&f=0&q=%title%`, same as Taiga).

Group **Automation**:
- Checkbox "Check new torrents automatically" (default on).
- "Interval:" numeric spinner 10-3600 with suffix "(minutes)" (default 60); disabled when auto-check is off.
- ~~"When there are new torrents:" Notify me / Download immediately~~ (#165): replaced by **Download automatically** (switch, `automatic.enabled`), **Wait for a better release** (select, `automatic.wait_minutes`), **Also search for groups your filters name** (switch, `automatic.group_searches`) and **Notify me** (switch, `automatic.notify`), see 8.11.
- Seiton (#165): the Automation group moved to the Automatic downloads tab (11.0); this tab keeps the sources and custom feeds.

### 11.2 Downloads (`IDD_SETTINGS_TORRENTS_DOWNLOADS`)

Group **Download queue** (two selects side by side): sort by `Sort by episode number` (default) | `Sort by release date`; order `In ascending order` (default) | `In descending order`.

Group **Download location**:
- Checkbox "Use anime folders as the download folder" (default on).
- Checkbox "If no anime folder is set, use this folder instead:" (default off; enabled only when the previous is on).
- Folder combo (editable; drop-down lists the library folders) + browse button `...` (dialog "Select Download Folder"); enabled only when both checkboxes are on. Default empty.
- Checkbox "Create a subfolder using the anime title as its name" (default off; enabled like the folder combo).
- Static note: "Note: This feature is only supported by aria2, Deluge (deluge-console), PicoTorrent, qBittorrent, Transmission (transmission-remote) and uTorrent." (shown for External client mode; hidden for API clients, which always honour the destination.)

Group **BitTorrent client** (Taiga only had the External mode; Seiton adds a client selector first):
- **Client**: select `Default application / custom application (external)` | `qBittorrent (Web API)` | `Transmission (RPC)`; default qBittorrent (#35: no "Add torrent" dialog, saves into the anime folder; installs that saved `external` keep it). Non-external modes show a link "Configure connection..." (Clients tab).
- External mode: checkbox "Open downloaded .torrent files" (default on); radio "Use the default application associated with .torrent files" (default) / "Use a custom application:"; path edit + browse button `...` ("Select Torrent Application", filter Executables); path edit enabled only when "custom" selected and "open" is on. Default path empty (D-3; Taiga's `C:\Program Files\qBittorrent\qbittorrent.exe` default is dropped, TOR-13).
- Advanced (Advanced > Settings list, 11.5): `use_magnet`, `torrent_file_dir`, `archive_limit`.

### 11.3 Filters (`IDD_SETTINGS_TORRENTS_FILTERS`)

Checkbox **Enable torrent filters** (default on) with caption "Filters allow you to download the files you want and ignore the others."; when off, the list and toolbar are disabled (filters are skipped entirely in examine, 7.2).

List (checkbox per row = `enabled`, funnel icon by action: cross/tick/plus): columns **Name** (400 px) and **Applies to** (100 px, right): `All` when `anime_ids` empty else `{N} anime`. Seiton (#165): the action is a pill (**Skip**, **Select**, **Prefer**), the name has the filter's sentence under it (11.0), and the right column reads "Matches N now" / "No matches now" (`filter::filter_matches` over the current feed: scope and conditions, whatever the action). The editor (10.3) shows the same pill, sentence and count for the filter being edited, updated as values are typed; its labels read "Skip matched items", "Skipped items" (was "Discard type"), "Dim skipped items" and "Hide skipped items". Toolbar (tooltips verbatim): `Add new filter...`, `Delete filter`, separator, `Move up`, `Move down`, separator, `Import filters...`, `Export filters...`, separator, `Reset filters`. Row behaviours: double-click opens the editor at page 1 (`Edit Filter`); Delete key deletes the selected row; toolbar enable rules: Delete when a row is selected, Up when index > 0, Down when index < count-1. **Add**: opens the wizard with an empty filter; on OK with >= 1 condition appends it (empty name -> "New Filter"). **Reset filters**: confirmation dialog (title "Reset Torrent Filters", info icon) main instruction "Are you sure you want to reset the filters?" content "All custom filters will be lost." buttons Yes/No; Yes -> clear and install the default presets (8.10). Import/Export per 8.8. Deleting/reordering applies to the working copy until OK.

### 11.4 Auto-downloader and Clients tabs (P1)

*Auto-downloader tab* is specified in 13.9. *Clients tab*: qBittorrent group: Host (default `127.0.0.1`), Port (default `8080`), Username, Password (masked, keyring), Executable path (optional; when set Seiton starts qBittorrent if not running, 15.1), Category, Tags, "Add paused", "Automatic Torrent Management" (default off, see 15.1), "Sequential download" (off); Transmission group: Host, Port (`9091`), Username, Password, "Use HTTPS", Executable path (optional); each with **Test connection** (calls `app/version` or `session-get`, reports version or the error) and a status dot.

### 11.5 Advanced list additions (SET-ADV-02, `T1:ui/dlg/dlg_settings_advanced.cpp`)

Name/Value rows (double-click edits via an input dialog titled "Advanced Setting"): `Torrents / Archive limit` (int, default 1000), `Torrents / Download path for .torrent files` (path, default empty = app data), `Torrents / Use magnet links if available` (bool, default false). Seiton P2 adds `Torrents / Tracker list for generated magnets`.

### 11.6 Cache page (DATA-07, STAT-03)

Checkbox rows with counts (`RefreshCache`): `Torrent files`: `{N} item(s), {size}` (count and size of stored `.torrent` files); `Torrent history`: `{N} item(s)` (archive size); Seiton adds `Torrent feed cache` (snapshots) and `Torrent search cache`. **Clear** button enabled when any box is checked; clearing Torrent files deletes files in `torrent_file_dir`; clearing Torrent history empties the archive (`archive.Clear(); Save()`); clearing feed cache deletes snapshots (never while offline without a confirmation warning: offline caches are the only data source). The download queue and auto-downloader queue are never cleared silently (ARCHITECTURE).

### 11.7 Per-anime settings (MEDIA-13)

In the anime details dialog **Settings** tab (group Titles): "Torrent search" line edit (`torrent_search_title` override; empty = default), checkbox "Use the first alternative title to search for torrents" (`torrent_use_first_synonym`), and the line `Fansub group preference: "A" or "B" (Change)` / `None (Change)` (8.10). A "Auto-download" button (P1) opens the rule list/editor for that anime (13.8).

---

## 12. Search: feed search, smart search, batch logic (TOR-09, TOR-10)

### 12.1 Two search mechanisms

1. **Feed search** (Taiga, P0): substitute `%title%` in a source's search URL, fetch as a normal feed, examine like any feed (6.3, 9.6). Works for any custom RSS.
2. **Smart search** (Seanime, P1): per-anime search with episode/resolution/batch/best-release filters, previews and batch handling (12.2-12.6).

### 12.2 Provider abstraction (replaces Seanime's extension runtime)

Seanime delegates search to JS "provider extensions" (`SEA:extension/hibike/torrent/types.go`); the extensions are not in the clone and the runtime is excluded (TOR-12). Seiton implements the same interface natively for the built-in sources:

```rust
pub trait TorrentProvider: Send + Sync {
    fn id(&self) -> &str; fn name(&self) -> &str;
    fn settings(&self) -> ProviderSettings;   // {can_smart_search, smart_filters: Vec<SmartFilter>, supports_adult: bool, kind: Main|Special}
    async fn get_latest(&self) -> Result<Vec<ProviderTorrent>>;
    async fn search(&self, opts: SearchOptions) -> Result<Vec<ProviderTorrent>>;         // {media, query}
    async fn smart_search(&self, opts: SmartSearchOptions) -> Result<Vec<ProviderTorrent>>;
    async fn magnet_link(&self, t: &ProviderTorrent) -> Result<String>;   // no scraping when known
    async fn info_hash(&self, t: &ProviderTorrent) -> Result<String>;
}
pub enum SmartFilter { Batch, EpisodeNumber, Query }   // Resolution/BestReleases dropped with their drawer controls (#50)
pub struct SmartSearchOptions { query: String, batch: bool, episode_number: u32 }
pub enum QuerySyntax { Nyaa, AnimeTosho }   // smart_query(media, options, syntax), 12.4
pub struct SearchMedia { id, id_mal, status: String, format: String, english_title: Option<String>, romaji_title: String,
                         episode_count: i32 /* -1 unknown */, absolute_season_offset: u32, synonyms: Vec<String> /* only those with a season */,
                         is_adult: bool, start_date: Option<FuzzyDate> }
pub struct ProviderTorrent {                        // = hibiketorrent.AnimeTorrent
    provider: String, name: String, date: String /* RFC3339 */, size: i64, formatted_size: String,
    seeders: i32 /* -1 unknown */, leechers: i32, download_count: i32,
    link: String /* details page */, download_url: String, magnet_link: Option<String>, info_hash: String,
    resolution: String, is_batch: bool, episode_number: i32 /* -1 unknown */, release_group: String,
    is_best_release: bool, confirmed: bool,
}
```

`FeedProvider` wraps a `FeedSource`: `get_latest` = fetch `latest_url` and convert each `TorrentItem` to `ProviderTorrent` (`name = title`, `date = RFC3339(pub_date)`, `size`, `seeders = seeders.map_or(-1, ..)`, `link = info_link or link`, `download_url = link if not magnet`, `magnet_link`, `info_hash`, `is_best_release = extra["nyaa:trusted"] == "Yes"`, `episode_number = -1`, `confirmed = false`). Provider capabilities:

| Provider | can_smart_search | smart filters | search |
|---|---|---|---|
| nyaa | yes | Query, EpisodeNumber, Batch | `q=` |
| animetosho | yes | Query, EpisodeNumber, Batch (+ AniDB ids P2) | `q=` (+ `aid=`/`eid=`) |
| tokyotosho | no | - | `terms=` simple |
| anidex | no | - | `q=` simple |
| subsplease | no | - | none: "search" filters the cached latest feed client-side (case-insensitive substring of the query in the title) |
| custom | no | - | only if a search URL template exists |

### 12.3 Search flow (`SEA:torrents/torrent/search.go:searchAnime`)

```
providers = ids from options.provider (comma list), first = MAIN; unknown ids skipped; if none resolve and 1 id was requested -> default provider; none -> error "torrent provider not found"
if type==Smart and MAIN cannot smart search -> error "provider {id} does not support smart search" (fatal)
secondary providers that cannot smart search fall back to simple search
simple search with empty query: query = clean_media_title(media.romaji)         // 12.4
animeMetadata = mapping.metadata(media.id)  (cached; may be None offline)
queryMedia.absolute_season_offset = animeMetadata.offset() (0 if none); anidb_aid = mappings.anidb_id; anidb_eid = episodes[str(episode)].anidb_eid
run all providers concurrently; ONLY an error from the main provider fails the search; secondary errors are ignored
torrents = concat(provider results), each with provider id filled
  - empty info_hash := name                                    (never empty)
  - best releases first, then others; dedupe by info_hash (first wins)
metadata for each torrent: parsed = habari(name) (LRU 100 by name); distance = min Levenshtein(parsed.title, media.all_titles()) else 1000
sort: is_best_release first, then seeders descending (stable)
previews (smart search only unless skip_previews): 12.5
smart search with no error and no results -> run once more as the simple search; the response is marked `broadened` and the drawer says "No exact matches, showing broader results" (#50)
cache: key smart "m{media_id}-{query}-{episode}-{batch}", simple "s{media_id}-{query}"; per provider-set cache
TTL: 1 min if no torrents or (smart with previews requested and no previews); 5 min if media RELEASING; else 30 min (`constants.GcTime`, verified by `TestSearchCacheTTL`). `fresh` bypasses the read.
```
Offline (D-29): a failed search returns the cached entry for the same key regardless of TTL, marked stale; the UI shows "Offline: showing results from {time}".

### 12.4 Query builders (helper semantics from `SEA:goja/goja_bindings/scanner_utils.go`, `util/strings.go`)

Normalization functions come from the matching crate (`seiton-matching::title_normalization`, recon 2.8): `normalize_title(title) -> {normalized, clean_base, denoised, season, part}`. Search helpers:

```rust
fn sanitize_for_search(s) -> String   // replace each of [ ( ) [ ] { } | " ' ~ * ? \ ^ ! ] with a space, collapse runs of spaces, trim
fn base_title(title) -> String        // denoised if non-empty else clean_base if non-empty else normalized
fn build_season_query(title, season) -> String {          // season <= 1 -> base
    let b = sanitize(base_title(title)); if season<=1 { b } else { format!("({b} S{s:02} | {b} S{s} | {b} Season {s})") } }
fn build_part_query(title, part) -> String {              // part <= 1 -> base
    if part<=1 { base } else { format!("({b} Part {p} | {b} Part {roman(p) for 2..=9})") } }
// No ordinal variants ("3rd Season", "2nd Cour"): one in an OR group makes Nyaa return nothing (#50).
fn build_smart_search_titles(titles: &[String]) -> SmartTitles { titles, season, part } {
    for each title: season = first extract_season_number(title) > 0; part = first extract_part_number(title) > 0;
      add sanitized: denoised, clean_base, and the prefix before ':' or ' - ' when the prefix length >= 5 (each sanitized), deduped case-insensitively
}
fn clean_media_title(t) -> String   // simple search: replace " - " with " ", remove : ! ' ; * ( ) [ ] then trim
```
`ordinal(n)`: 1st, 2nd, 3rd, 4th ... 11th, 12th, 13th, 21st (`util.IntegerToOrdinal`). `extract_season_number` is recon 3.1.

**Smart query assembly for Nyaa/AnimeTosho (Seiton design, U-3):** Seanime's extension code is not available, so the following is Seiton's design using the helpers above; it is deliberately conservative because results are re-parsed and filtered client-side.

```
titles = build_smart_search_titles([romaji, english] + synonyms_with_season)
title_expr:
   if season > 1 (from titles or media): "(" + build_season_query(t, season) for the first 2 distinct base titles joined by " | " + ")"
   else if part > 1: build_part_query(first title, part)
   else: '("' + first up to 3 distinct sanitized titles joined by '"|"' + '")'
episode_expr (non-batch, episode n known):  (nn|Enn[|SssEnn])   where nn = format!("{n:02}") for n < 100 else n, ss = season 2-digit (only when season > 1)
absolute pass (only when offset > 0 and episode n known): base title (no season words) + (abs|abs_2digit) where abs = n + offset; executed as a second query when the first returns < 3 torrents
batch_expr: (batch|complete|BD|BluRay|BDRip)
   no "Blu-ray" / "01-{count}": a quoted hyphenated phrase in the OR group empties or guts Nyaa's result (#50)
final query = join non-empty of [title_expr, batch ? batch_expr : episode_expr] with single spaces
user query non-empty -> it REPLACES title_expr (the user is refining the title); other expressions still apply

AnimeTosho (QuerySyntax::AnimeTosho, #50): no OR operator; every term is required, so "(a|b)" means a AND b
and both the quoted-title group and "(04|05)" match nothing. Plain term lists instead:
   title = user query, else sanitized base_title(romaji) (drops season words and stopwords)
   main  = title + (batch ? "batch" : "{nn}" when episode n known)
   absolute pass = base title + "{abs_nn}"
```
URL: Nyaa `https://nyaa.si/?page=rss&c=1_2&f=0&q={pct(query)}`; AnimeTosho `https://feed.animetosho.org/rss2?only_tor=1&q={pct(query)}`. Result count is capped by the source (Nyaa ~75 per page: paging unsupported by RSS; the query must be selective).

After fetching, results that cannot plausibly be the target are demoted client-side: `confirmed = true` when `identifier` maps the parsed name to `media.id` (and, for episode search, the parsed/redirected episode equals the requested one); others are kept but sorted after confirmed ones when smart search is on (`Show only matching` toggle default on; filter = confirmed OR distance <= 3).

### 12.5 Preview and batch detection (`createAnimeTorrentPreview`)

```
parsed = metadata_cache[name]
is_batch = t.is_best_release || t.is_batch
        || (!media.is_movie_or_single_episode()                       // total episodes == 1
            && (parsed.episode_numbers.len() > 1 || parsed.episode_numbers.len() == 0))
   // batch-keyword matching (ValueContainsBatchKeywords) is deliberately NOT used (commented out upstream)
if is_batch && !t.is_batch { t.is_batch = true }
fill t.release_group <- parsed.release_group if empty; t.resolution <- parsed.video_resolution if empty; t.formatted_size <- format_size(size) if empty
if is_batch -> Preview { episode: None (displayed as "Batch"), torrent }
if t.episode_number == -1 && parsed.episode_numbers.len() == 1 -> t.episode_number = parsed number
if t.confirmed -> t.episode_number = requested episode          // may be absolute
if t.episode_number == -1 && media.is_movie_or_single_episode() -> 1
if animeMetadata present:
    if t.episode_number >= 0 && t.episode_number > media.current_episode_count() -> t.episode_number -= metadata.offset()   // absolute -> relative
    same = is_probably_same_episode(parsed.episode_numbers, requested_episode, offset)
        // exactly one parsed number and (n == requested || n == requested + offset)
    if same -> build Episode from mapping metadata for the requested episode (display title falls back to the parsed title; if the episode number is missing in the mapping create a bare Episode with display "Episode N")
    else -> Preview { episode: None, torrent }
else Preview { episode: None, torrent }
previews sorted like torrents (best release first, seeders descending)
```
`Episode` here is the app's episode view model (title, number, airing date), only needed by the drawer's row rendering.

**Which episodes to look for (`SEA:library/anime/entry_download_info.go`).** `missing_episodes(media, progress, status, local_main_episodes, next_airing, mapping)`: skip when media NOT_YET_RELEASED; `current = media.current_episode_count()` (fallback: mapping's current count; error if unknown); episodes `1..=current` (with AniList/AniDB discrepancy handling from MATCH-19: episode 0 as "S1", specials); remove episodes >= `next_airing.episode`; remove episodes `<= progress` (progress forced to 0 when the list status is COMPLETED = rewatch); remove episodes present in the library; result = `episodes_to_download`. `can_batch = media.status == FINISHED && total_episodes > 0`; `batch_all = can_batch && no local main files && progress == 0`; `has_inaccurate_schedule = next_airing.is_none() && status == RELEASING`; `absolute_offset = mapping.offset()`.

**Default of the Batch switch in the drawer** (`torrent-search-container.tsx:shouldLookForBatches`): `can_batch && !episodes_to_download.is_empty() && !(end_date known && now - 6 days < end_date)` for download mode. Seiton adds `&& local main episodes <= 1` (D-43); `can_batch` already keeps it off for shows that are not FINISHED.

**Auto batch heuristics for quick searches** (`SEA:torrents/autoselect/search.go`, reused by the drawer's "Download missing" and by rules that opt into batches, P2): 

```rust
fn should_search_batch(m) -> bool {
    if m.is_movie() || !m.is_finished() { return false }
    if let Some(end) = m.end_date.full() { if end > now_utc - 14 days { return false } }   // "exactly 2 weeks ago" counts as allowed
    true                                                                                   // no end date or partial date -> true
}
fn validate_batch_results(ts) -> bool { !ts.is_empty() && (max(seeders) >= 15 || ts.len() > 2) }
// resolution fallback loop: for each resolution in the user's preference order run the search; first non-empty result set wins;
// batch first when should_search_batch; if batch results are not valid (or error) retry non-batch; when a valid batch is found also add
// the single-episode results; dedupe by info_hash.
```

### 12.6 Sorting and relevance display

Default order: best releases first, then seeders descending, then newest first; `seeders = -1` (unknown) sorts after known values. Row badges: resolution, seeders colour, "Batch", "Best release", "Confirmed", language/sub tags parsed from `parsed.language`/`subtitles`/`audio_terms` (multi-audio/dual). The `distance` value is shown as a tooltip on the title.

### 12.7 Release availability monitor (P2, `SEA:torrents/availability/monitor.go`)

Purpose: mark recently aired episodes in the schedule/dashboard with `available / checking / waiting / unknown` torrent availability. Seiton version is cache-first and cheap:

- Track an episode (media, n) when it aired within the last 24 h (`airing_at` from schedule cache; else AniList `nextAiringEpisode.airingAt - 7 days` when `next.episode == n + 1`; else the media `endDate` for the final episode when known).
- Availability check order: (1) the newest cached examined feed (any enabled source): identified item with `media_id`, `episode_high == n` (or offset-adjusted) -> `available`; (2) if not found and network is up: run one smart search for that episode on the default source (results limited to 1 provider) and mark `available` if any confirmed result; (3) else `waiting` (or `unknown` on error/offline).
- Re-check every 5 minutes (max 4 concurrent), stop tracking after `airing + 24 h` or after `available`. Results are in-memory only. Disabled by `monitor.availability_enabled = false`.

---

## 13. Auto-downloader (TOR-14)

> **Being replaced (#165).** Automatic downloads on the filter path (8.11) take over this section's job. The auto-downloader below still runs alongside until its rules and profiles are migrated to filters and it is removed in a later change of #165; downloads it starts and the filter path's count as "Already downloading" for each other (#37).

Independent from the Taiga filter path: rules act per anime, do not use filters, and run in the background even when the Torrents page is closed. Both paths share: the source fetch layer (5, 6), the download service (14), the archive (dedupe by hash) and notifications.

### 13.1 Concepts

- **Rule**: "for anime X, look for torrents matching these text/quality constraints and download new episodes to folder D" (3.4 `AutoDlRule`). One anime may have several rules (e.g. different groups).
- **Profile**: reusable constraints and scoring (`AutoDlProfile`); *global* profiles apply to every rule; a rule may additionally reference one profile.
- **Item**: a queue record (`AutoDlItem`) created when a torrent is chosen for an episode; states: **delayed** (waiting for a better release), **queued/manual** (`downloaded=false`, needs the user), **downloaded** (handed to the client; kept until the library scan sees the file).
- **Run**: one execution of the algorithm below (timer, manual "Check RSS feed", or startup).

### 13.2 Settings (`torrents.autodl`, 4.2)

`enabled` (default off), `interval_min` (default 20, minimum 15: values below 15 are ignored and 20 used, `SEA:autodownloader.go:start`), `download_automatically` (default on: hand torrents to the client immediately; off: create queue items with "Manual action required"), `strict_season_check` (default on; Seanime `EnableSeasonCheck` default off, D-4), `sources` (default provider ids), `per_rule_search` (P2), `notify`. Changing settings restarts the timer; disabling stops it; enabling starts a run after 30 s (not immediately) so the app can finish startup.

### 13.3 Run algorithm

```
run(is_simulation, rule_ids: Option<Vec<i64>>):
  if !settings.enabled -> return
  if offline (Connectivity::Offline) -> skip fetch+match; still execute delayed-item promotion and the queued-item retry that need only the local client; return          // 13.11
  data = fetch_run_data()                   // 13.4
  if data.rules.is_empty() -> done
  candidates = group_candidates(data)       // 13.5-13.6  rule -> episode -> [Candidate]
  result = select_and_download(candidates)  // 13.7-13.8
  result += download_delayed_items()        // 13.8
  retry queued (client was down) items      // 14.7
  if !simulation && result.handled > 0 -> notify (18.2)
```

### 13.4 Data fetch (`fetchRunData`, `fetchTorrentsFromProviders`)

1. Load enabled rules (filtered by `rule_ids` when given) and all profiles. Drop provider ids that no longer exist from rules/profiles.
2. Local index snapshot: `LibraryIndex` (per media: main-file episode numbers), list entries (progress, status), queue items.
3. Providers to use: the default sources (`autodl.sources`, first = default) plus every provider referenced by an enabled rule (`rule.providers`), by the rule's profile, or by a global profile. If the default source id is not found: pick the provider referenced by the most rules; else the first enabled source.
4. For each provider, concurrently:
   a. `get_latest()` -> normalize each torrent (parse with habari).
   b. Determine relevant rules: rules whose `providers` contains this provider; else (no rule providers) rules whose profile lists this provider; else (no providers anywhere) rules when this provider is the default.
   c. Build `release_group -> [resolutions]` from the relevant rules (`getReleaseGroupToResolutionsMap`): effective resolutions = rule's, else union of (global profiles + rule profile) resolutions; effective groups = rule's, else same union of profile groups; if no resolutions use the sentinel `"-"`; per group dedupe.
   d. For each `(group, resolutions)` concurrently: for the first **two** resolutions (stop at a `"-"`): one search `query = "{group} {resolution}"` (2 requests/s per provider); if none of these returned anything (or only `"-"`), search `query = "{group}"` once. Search results are added to the pool. (Providers without search, e.g. SubsPlease, skip step d.)
   e. **P2 `per_rule_search`**: additionally for each relevant rule with `episode_type = recent`, one smart search for `next_episode = max(progress, highest_queued) + 1` with the rule's resolution/terms (12.4). Not in Seanime.
5. Merge pools of all providers: drop items without a known info hash (`InfoHash == ""`, as Seanime does; D-30: Seiton additionally derives the hash from the magnet or a fetched `.torrent`, so AnimeTosho/SubsPlease/TokyoTosho items qualify, Nyaa provides it natively); dedupe by lowercase hash (first wins). Normalized torrent = `{item, parsed, source_id}`.
6. Existing hashes = lowercase hashes from the torrent client list (if reachable; failures are ignored with a warning) ∪ archive hashes ∪ hashes in `torrent_download` (HandedOff) ∪ hashes of non-delayed `autodl_item` rows.

### 13.5 Candidate grouping (`groupTorrentCandidates`)

```
for rule in rules (skip if rule.media_id == 0):
    rule_profiles = global profiles ∪ {rule.profile} (deduplicated by id)
    entry = list entry for rule.media_id; if not in the user's list -> skip the rule ("This anime is not in your library" in the UI)
    queued = autodl_item rows of that media
    for t in torrents:
        if t.hash in existing_hashes -> continue
        (episode, follows) = torrent_follows_rule(t, rule, entry, rule_profiles)             // 13.6
        if !follows || episode <= 0 -> continue
        if is_episode_already_handled(episode, rule.custom_episode_offset, rule.id, rule.media_id, library, queued) -> continue
        (score, required_min) = calculate_candidate_score(t, rule_profiles)                   // 13.7
        if score < required_min -> continue
        candidates[rule.id][episode].push(Candidate{t, score})
```

### 13.6 `torrent_follows_rule` (`SEA:autodownloader.go:torrentFollowsRule`)

Checks run **in this order; the first failure rejects**:

1. **Provider match**: `rule.providers` empty or contains `t.source_id`.
2. **Release group**: `groups = rule.release_groups` if non-empty else the union of all `release_groups` of the rule's profiles (global + specific), deduplicated. Empty = any. Otherwise `eq_ignore_case(parsed.release_group, g)` for some `g`; a torrent with no group fails when groups are set.
3. **Resolution**: `res = rule.resolutions` if non-empty else union of profile resolutions. Empty = any. If `res` set and `parsed.video_resolution` empty -> reject. Else `extract_resolution_int(normalize_resolution(parsed))` equals that of some entry (5.6; bug-fixed variant).
4. **Title** (`is_title_match`, 13.6.1).
5. **Additional terms** (13.6.2).
6. **Excluded terms** (13.6.3).
7. **Constraints** (13.6.4).
8. **Profile validity checks** for every rule profile (`is_profile_valid_checks`, 13.6.5).
9. **Season and episode** (`is_season_and_episode_match`, 13.6.6) -> `(episode, ok)`.

#### 13.6.1 Title match

```rust
match rule.title_comparison {
  Contains => parsed.title.to_lowercase().contains(&rule.comparison_title.to_lowercase())
           || torrent.name.to_lowercase().contains(&rule.comparison_title.to_lowercase()),
  Likely => {
     let torrent_title = parsed.title;
     let comparison = rule.comparison_title.replace('[', "").replace(']', "");
     // 1. compare with the rule's comparison title minus its season
     let pc = habari::parse(&comparison);
     if !pc.title.is_empty() && !pc.season_numbers.is_empty() {
         let mut ct = pc.title;
         if !pc.release_group.is_empty() { ct = format!("{} {}", pc.release_group, ct).trim() }   // habari may read "[X]" as a group
         if levenshtein_ci(&torrent_title, &ct) < 4 { return true }
     }
     // 2. compare with the media's titles (romaji, english, synonyms-with-season when > 1 synonyms)
     let mut variations = vec![torrent_title.clone()];
     if let Some(season) = parsed.season_numbers.first().and_then(|s| s.parse::<u32>().ok()) {
         if season > 1 {
             variations = vec![ format!("{title} Season {season}"), format!("{title} S{season}"), format!("{title} {ordinal(season)} Season") ];
         }
     }
     let best = variations.iter().filter_map(|v| best_sorensen_dice(v, &media_titles)).max_by(rating);
     match best { Some(b) => b.rating > 0.8,
                  None => sorensen_dice_ci(&torrent_title, &comparison) > 0.8 }      // fallback; unreachable when the media has titles
  }
}
```
`0.8` = `ComparisonThreshold`. `levenshtein_ci`: case-insensitive edit distance, unit costs. `sorensen_dice_ci`: adrg/strutil semantics: lowercase, n-gram size 2 on runes, similarity = `2*|A∩B| / (|A|+|B|)` over bigram **multisets** (U-2: verify against adrg source; any string shorter than 2 runes yields 0 unless both are equal/empty). `best_sorensen_dice(a, titles)` = max rating over `titles` (plain scan; do not port Seanime's leading-nil quirk, recon gotcha 4).

Consequences worth keeping in tests: `Contains` requires the *rule's comparison title* to be a substring of the parsed title OR raw torrent name (so a season-suffixed comparison title fails against releases that omit the season). `Likely` passes "Oshi no Ko 3rd Season" releases for a season-2 rule at this stage; the season check (13.6.6) rejects them when enabled.

#### 13.6.2 Additional terms (`isAdditionalTermsMatch`)

`rule.additional_terms` is a list; **every entry must be satisfied (AND)**; an entry is a comma-separated list of alternatives, satisfied when the lowercase torrent name contains ANY alternative (lowercase, trimmed). Empty list = pass. Example: `["H265,H.265,H 265,x265", "10bit,10-bit,10 bit"]` = (any h265 spelling) AND (any 10-bit spelling). Empty alternatives (e.g. trailing comma) are ignored in Seiton (D-31: Seanime's `Contains(name, "")` is true, making an entry with an empty alternative always pass).

#### 13.6.3 Excluded terms

For each entry split on `,`, trim, lowercase; if the lowercase torrent name contains any non-empty alternative -> reject (empty alternatives ignored, D-31). Empty list = pass. Case-insensitive.

#### 13.6.4 Constraints

`min_seeders`: reject if `t.seeders >= 0 && rule.min_seeders > 0 && t.seeders < rule.min_seeders` (unknown seeders = pass). `min_size`: reject if `t.size > 0 && rule.min_size != "" && parse_bytes(min_size) ok && t.size < min`. `max_size` likewise with `>`. Unparsable size strings are ignored. `parse_bytes` (`StringToBytes`): trim, uppercase; empty -> 0; replace `IB`->`B`; suffix `TB|GB|MB|KB|B` with **binary** multipliers 1024^4..1024 (all units 1024-based); otherwise parse the whole string as a float (bytes); result truncated to i64.

#### 13.6.5 Profile validity (`isProfileValidChecks`)

For each profile: (a) `min_seeders`: reject if `seeders >= 0 && min_seeders > 0 && seeders < min_seeders`; (b) `min_size`/`max_size` as 13.6.4 when `size > 0`; (c) conditions: for each condition compute `is_match`: regex (`Regex::new(term)` on the ORIGINAL-case name; invalid regex = no match) or comma-separated case-insensitive substring alternatives; `Block` + match -> reject immediately; `Require` + match -> mark that condition id satisfied; after the loop every `Require` condition must be satisfied (identified by condition `id`; ids MUST be unique within a profile) else reject. `Score` conditions do not affect validity.

#### 13.6.6 Season and episode (`isSeasonAndEpisodeMatch`)

Inputs: parsed data, rule, list entry/media (`current = media.current_episode_count()`, -1 unknown), settings.

```
if parsed.episode_numbers.len() > 1 -> reject                     // ranges/batches are never auto-downloaded
episode = 1; has_number = false
if len == 1 { if let Ok(n) = parse(number) { episode = n; has_number = true } }
if !has_number:
    if current == 1 || media.format == MOVIE -> return (1, ok)    // single-episode works/movies
    return reject
has_absolute = false
if rule.custom_episode_offset > 0 {
    episode -= offset; has_absolute = true
    if episode < 1 { episode = 1; has_absolute = false }          // Seanime: clamps to 1 (D-28: Seiton rejects instead when episode < 1 after offset)
} else if current != -1 && episode > current {
    // absolute numbering from mapping
    let off = mapping.offset(media)   // first episode's absolute number - 1
    if off > 0 { has_absolute = true; episode -= off }
}
if !has_absolute && episode > current -> reject                   // (with current == -1 this passes: unknown count means anything goes)
if settings.strict_season_check && !has_absolute && rule.title_comparison == Likely {
    if let Some(season) = parsed.season_numbers.first() parsed as int, season > 1 {
        let pc = habari::parse(rule.comparison_title);            // NOT bracket-stripped
        if pc.season_numbers.is_empty() -> reject
        if season != pc.season_numbers[0] -> reject
    }
}
match rule.episode_type {
    Recent   => if entry.progress > episode { reject } else { (episode, ok) }
    Selected => if rule.episode_numbers.contains(episode) { (episode, ok) } else { reject }
}
```
(`entry.progress > episode` uses the list progress; equality passes here but is caught by `is_episode_already_handled`, 13.5.) The `episode` returned is the season-relative number used for queue items and library checks.

`is_episode_already_handled(episode, offset, rule_id, media_id, library, queued)`: true if the library has the episode for that media (`episode`, or `episode - offset` when `offset != 0`); or `list.progress >= episode`; or a queued item of the same media exists with `item.episode == episode` (or `== episode - offset` when `offset != 0`), from *any* rule, except this rule's own delayed item (upgraded/promoted instead, 13.8). Seiton also skips episodes covered by a download that is queued, being added or handed to the client (manual and batch downloads included, by their episode range), and episodes another rule already picked in the same run, so each episode of an anime is downloaded once (#37; Seanime checks per rule).

### 13.7 Scoring and best-candidate selection

- `calculate_candidate_score(t, profiles) -> (score, required_min)`: score = the sum, over the active profiles, of `condition.score` for every condition with action Score that matches (same matching as 13.6.5: regex on original-case name or case-insensitive comma alternatives); `required_min = max(profile.minimum_score)` over active profiles (the strictest wins; default 0). Reject candidates with `score < required_min`.
- `select_best_candidate(cands)`: sort by score descending, then by `seeders` descending (stable; unknown seeders = -1); take the first.
- Multiple candidates for one `(rule, episode)`: only the best is acted on per run.

### 13.8 Decision, delay and item state machine

Per `(rule, episode)`: `stored = item with (episode, rule_id)` among the media's items.

```
delay settings from the rule's profiles: has_delay = any p.delay_minutes > 0; delay = max(delay_minutes); skip_score = max(skip_delay_score)
   D-32: skip applies only when skip_score > 0:  score >= skip_score.  (Seanime: `score < skip` with skip=0 is false for any score >= 0, silently disabling delays.)

A. stored exists and !stored.is_delayed  -> nothing (already handled)
B. stored exists and stored.is_delayed:
     1. if best.score > stored.score: upgrade the stored row (torrent_json, link, hash, magnet, name, score) WITHOUT resetting delay_until
     2. if skip_score > 0 && stored.score >= skip_score -> download now (promote)
     3. else if now > stored.delay_until -> download now (promote)
     4. else keep waiting
C. no stored item (new episode):
     if has_delay && !(skip_score > 0 && best.score >= skip_score): insert delayed item (delay_until = now + delay minutes, torrent_json serialized, magnet if known)   -> counts as "delayed"
     else download_torrent(...)
download_torrent(t, rule, episode, score, existing_item):
     recheck: if no existing item and a non-delayed item for (media, episode) exists now -> skip
     magnet = existing_item.magnet if present else provider.magnet_link(t); on failure derive `magnet:?xt=urn:btih:{hash}` from the hash; else skip with error log
     if simulation -> record SimulationResult; return (downloaded = download_automatically, queued = !download_automatically)
     if download_automatically:
         hand to DownloadService with destination = rule.destination (14): on success downloaded = true; on any failure (client not running, add error) fall back to queued (downloaded = false, log warn)
         if the torrent already exists in the client (hash) -> return without creating an item (Seanime returns empty result)
     insert or update item: downloaded flag, is_delayed=false, score, torrent_json; emit "item added" event
```
`download_delayed_items()` (end of every run): for all items with `is_delayed` and `now > delay_until`: find the rule (skip if missing or disabled), deserialize `torrent_json` (skip if missing/invalid), call `download_torrent(..., existing_item)`. This lets delayed items complete even when the feed no longer contains the torrent.

Item lifecycle summary: `delayed --(expires or skip score)--> queued/manual --(user clicks Download or auto)--> downloaded --(library scan sees the file)--> deleted`. Manual queue actions (13.9): **Download** (adds the stored magnet to the client with the rule's destination; on success marks `downloaded=true`) and **Remove**.

### 13.9 UI (Zeron style; `SEAWEB/auto-downloader/*`)

Page **Auto Downloader** (sidebar entry under Torrents or a tab in the Torrents page; NAV decision left to the app shell) with pill tabs **Rules**, **Profiles**, **Queue** (with count badge), **Settings**.

**Rules tab.** Warning alert when disabled ("The auto downloader is currently disabled. Enable it here."). Intro line "Rules allow you to programmatically download new episodes based on the parameters you set." Toolbar: **New Rule** dropdown (`One series`, `Multiple series at once`), **Check RSS feed** button (disabled when the auto-downloader is disabled; triggers a run), overflow menu with **Remove no longer airing media** (confirm dialog title "Remove no longer airing media", text "This action will remove all rules that no longer have media airing (finished). Are you sure you want to continue?"; deletes rules whose media status is FINISHED). Empty state "No rules". Rule cards, sorted: rules whose media is missing from the list last; then RELEASING first, FINISHED after, NOT_YET_RELEASED last; then title. Card content: cover thumbnail (opens preview), title line `Rule for "{comparison_title}"`, an RSS icon (green when enabled, grey when disabled, red when the media is not in the list), then divider-separated chips: provider names (rule providers + global profile providers), release groups, resolutions, episode type ("Recent releases" / "Select episodes"), profile names (tooltip "Profiles"), status text ("No longer airing" in orange when FINISHED; "This anime is not in your library" in red). Clicking a card opens the **Edit rule** modal.

**Rule editor** (modal, max width ~896 px; same form for create and edit; anime cannot be changed when editing):
- Switch **Enabled** (default on).
- **Anime** combobox (create only; hidden when opened from an anime): options = user list anime with cover, title, status text; filter toggle button cycling `Showing airing only` / `Showing airing & upcoming` (default) / `Showing all` (persisted); sorted by title.
- Banner "No longer airing" (orange) when the media is FINISHED.
- **Destination** directory selector (label "Destination", help "Folder in your local library where the files will be saved"; folder may not exist yet; must be an absolute path, validated on save: errors "destination is required", "destination must be an absolute path"). Default: the anime's existing library folder; else `<primary library folder>/<sanitized anime title>`. Sanitizing: replace each of `< > : " / \ | ? *`, control chars, `.`, `!`, `` ` `` with a space; trim; strip leading/trailing dots; collapse whitespace; empty -> `Untitled`.
- Section **Title**: text **Comparison title** (required; default = romaji title when empty); radio cards **Type of search**: `Most likely` ("The torrent name will be parsed and analyzed using a comparison algorithm", default) and `Exact match` ("The torrent name must contain the comparison title you set (case insensitive)"); for "Most likely" a preview lists "Will also use these titles:" (English, romaji, synonyms).
- Section **Episodes** (dimmed and disabled for movies / single-episode anime): radio cards **Episodes to look for**: `Recent releases` ("New episodes you have not yet watched", default) / `Select` ("Only the specified episodes that aren't in your library"); for Select an **Episode numbers** chip input (numbers; saving with none shows "You must specify at least one episode number"); for Recent a number field **Episode number absolute offset** (help "For example, if the release group starts numbering at 13 instead of 1, set this to 12.", default 0).
- **Profile** select (single, optional, "Select a profile").
- **Release groups** chip list (placeholder "e.g. SubsPlease"); **Resolutions** chip list (placeholder "e.g. 1080p").
- Section **Constraints**: **Min Seeders** (number >= 0), **Min Size** (placeholder "e.g. 100MB"), **Max Size** (placeholder "e.g. 2GB or 10GiB").
- **Providers** multi-select (sources; empty = defaults).
- **Additional terms** (collapsible; each entry placeholder "e.g. H265,H.265,H 265,x265"; help: entries are ANDed, commas inside an entry are ORed) and **Exclude terms** (same placeholder style; commas OR).
- Footer: **Run simulation** (edit only): runs the algorithm for this rule in simulation mode and shows a modal "Result" (`Simulation results for rule "{title}" (ID: {id})`) with a table (episode, torrent name, score, source, delayed) and a "Copy JSON" button; **Create**/**Update**; **Delete this rule** danger zone (edit only).

**Multiple series at once** (batch form): shared fields (enabled, release groups, resolutions, additional/exclude terms, title comparison type, min seeders/sizes, providers, profile) + a repeatable list of entries `{anime, destination, comparison title}`; creates one rule per entry with `episode_type = recent`; entries with empty destination or media are skipped.

**Anime details shortcut**: an "Auto Downloader" icon button on the anime page (visible only when the auto-downloader is enabled and the anime is in the list; primary style when rules exist) opens a modal listing that anime's rules and a "New rule" form pre-filled.

**Profiles tab.** List with create/edit/delete. Profile form fields: **Name** (required), **Global** switch (applies to all rules), **Release groups**, **Resolutions** (ordered = preference order), **Conditions** list (each: **Term** (help "Comma-separated case insensitive values or regex pattern"), **Regex** switch, **Action** select `Score`/`Block`/`Require`, **Score** number when Score), **Minimum score**, **Min seeders**, **Min size**, **Max size**, **Delay** ("Wait this many minutes before downloading"), **Skip delay score** ("Skip the delay if torrent score exceeds this value"; empty/0 = never skip, D-32), **Providers**. Deleting a profile sets rules' `profile_id` to null.

**Queue tab.** Help text "The queue shows items waiting to be downloaded or scanned." Items sorted by `updated_at` descending; each row: cover, torrent name (click opens `link`), status (`File downloaded` green + "Not yet scanned"; `Manual action required` blue italic; `Delayed` indigo italic + "for {relative time}."), "Added {relative time}", buttons **Download** (only when `!downloaded`) and **Remove**. Empty state "Queue is empty".

**Settings tab.** Cards: (1) **Enabled** switch, **Default provider** combobox; (2) **Download episodes immediately** (help "If disabled, torrents will be added to the queue."), **Interval** ("Every [ n ] minutes", min 15, toast "Interval changed to be at least 15 minutes" when lowered), (3) **Strict season check** (help "If enabled, the torrents and media titles should contain the same season number. This can lead to false negatives."). The Debrid switch is omitted (24).

### 13.10 Simulation

`run(is_simulation = true)` executes 13.3-13.8 without writing items or contacting the client; `SimulationResult{rule_id, media_id, episode, link, hash, torrent_name, score, source_id, is_delayed}` rows are returned. `download_automatically` decides whether a simulated result reports "would download" or "would queue". Simulation ignores `existing_hashes` from the client only if the client is unreachable.

### 13.11 Offline and failure behaviour

- No connectivity: skip fetch; status text "Auto-downloader waiting for connection"; the timer keeps running and the first successful connectivity change triggers a run after 10 s.
- Provider failure: log and continue with other providers; if all fail the run ends without changes; rules never fire on stale caches (a cached snapshot is not "new").
- Client unreachable: items become queued (manual) instead of downloaded; `retry_queued` (14.7) hands them over later.
- Feeds that return zero items or garbage: ignored.

### 13.12 Integration points

- **Library scan** completion -> `CleanUpDownloadedItems` (4.1).
- **List change** (progress updated, anime removed) -> rules referencing removed anime stay but show the red "not in your library" marker and are skipped.
- **Filters**: unrelated; but a torrent downloaded by a rule is added to the archive (`reason='rule'`) so it will appear discarded in the Torrents page.
- **Notifications**: 18.2.

---

## 14. Download pipeline (TOR-07, TOR-08)

One `DownloadService` serves manual downloads (Torrents page, search drawer, context menu), filter-driven automatic downloads (`new_action = Download`) and auto-downloader rules. It replaces Taiga's in-memory `download_queue_` (`T1:track/feed_aggregator.cpp:Aggregator::Download`, `HandleFeedDownload`) with a persistent FIFO (`torrent_download`, 4.1).

### 14.1 Enqueue

`Download(item)` enqueues exactly that item (any state). `Download(marked)` enqueues all items with `state == Selected` from the current examined feed, ordered by:

1. `media_id` ascending (unidentified = 0 sorts first; Taiga compared `anime_id`),
2. then by `settings.download.sort_by`: `episode_number` -> first parsed episode number, or `release_date` -> parsed `pub_date`; direction `settings.download.sort_order` (`ascending` default = oldest/lowest first, so episodes are queued in watch order). Unknown `sort_by` = keep feed order (stable sort; Taiga's `std::sort` returned false = unspecified order, D-35).

Deduplicate: an item whose `ItemKey`/hash already has an active (`Queued|Fetching|Adding`) row is not enqueued twice. Each row stores the resolved `destination` (14.3) and `client` so a later change of settings does not retarget queued items.

Processing is strictly one job at a time in FIFO order (`Fetching` = downloading the `.torrent` over HTTP, `Adding` = handing to the client). On terminal success or permanent failure the next job starts automatically (Taiga stalled the queue after an error because `HandleFeedDownloadError` did not resume, D-36). The UI shows status text per 9.6.

### 14.2 Method: magnet, `.torrent` file, or URL

```rust
fn is_magnet(item, settings) -> bool { (settings.download.use_magnet && item.magnet.is_some()) || item.link.starts_with("magnet") }
// value handed to the client when magnet: item.magnet.unwrap_or(item.link)
```
Decision per client kind:

| Client | Preferred payload | Fallbacks |
|---|---|---|
| External | if `is_magnet`: the magnet URI; else the downloaded `.torrent` file path | none (if the `.torrent` download fails the job fails) |
| qBittorrent / Transmission | magnet if available (item.magnet or built from `info_hash`, 5.6); else upload the downloaded `.torrent` bytes (qBittorrent multipart `torrents`, Transmission `metainfo` base64) | if the magnet is unusable and the `.torrent` link fails -> permanent error |

Rationale: API clients do not need the OS handler and magnets avoid an extra HTTP round trip (Seanime resolves magnets everywhere, `SEA:torrents/torrent/magnet.go:ResolveMagnetLink`: `t.MagnetLink` if it starts with `magnet:?`, else `t.Link` if magnet, else provider lookup, else error "magnet link not found"); external mode defaults to `.torrent` files as Taiga (`use_magnet=false`).

### 14.3 Destination (`T1:track/feed_aggregator.cpp:GetTorrentDownloadPath`)

```rust
fn download_path(media: Option<&AnimeView>, parsed_title: &str, s: &DownloadSettings) -> Option<PathBuf> {
    let mut path = None;
    // 1. anime folder
    if let Some(m) = media { if let Some(f) = &m.folder { if f.is_dir() { path = Some(f.clone()) } } }
    // 2. fallback folder
    if path.is_none() && s.fallback_on_folder {
        let mut p = PathBuf::from(&s.fallback_folder);
        if !p.as_os_str().is_empty() && s.create_subfolder {
            let name = sanitize_file_name(&subfolder_name(media, parsed_title, s));     // 14.3.1
            p = p.join(name);
            if create_dir_all(&p).is_ok() { if let Some(m) = media { set_anime_folder(m.id, &p) } }   // side effect: the new folder becomes the anime's folder
        }
        path = Some(p)  // note: empty fallback_folder yields an empty path -> treated as None below
    }
    path.filter(|p| !p.as_os_str().is_empty()).map(strip_trailing_separator)
}
```
- The whole computation is skipped when `use_anime_folder` is false (Taiga only computed it inside `if (GetTorrentDownloadUseAnimeFolder())` in `HandleFeedDownloadOpen`; so with the option off no destination is passed to the client at all). For API clients (which need an explicit save path) Seiton computes it whenever any of `use_anime_folder`/`fallback_on_folder` yields a path, and otherwise omits `savepath` so the client's own default applies.
- Auto-downloader rules use `rule.destination` (absolute, validated) and never this function.
- Side effect on folders: creating the subfolder and assigning it as the anime's folder MUST happen only after the user-visible download succeeded, not at enqueue time (D-37; Taiga assigned at computation time).
- `strip_trailing_separator`: remove a trailing `\` or `/` (Taiga: "gets mixed up as an escape character" in command lines). With Rust argv arrays this is defensive only.

**14.3.1 Subfolder name (P2 template):** `settings.download.subfolder_template` (default `%romaji%`, equals Taiga's `anime_item->GetTitle()`; fallback `parsed_title` when the anime is unidentified). Variables: section 20 plus folder-only `%romaji%`, `%english%`, `%native%` (fall back to romaji), `%year%` (start year), `%season%` (`Spring 2024` style). The evaluated string is sanitized by `sanitize_file_name` (`T1:base/file.cpp:ValidateFileName`): remove `<>:"/\|?*`, trim leading whitespace, trim trailing spaces and dots, then collapse runs of spaces to one. Windows reserved names (`CON`, `PRN`, `AUX`, `NUL`, `COM1..9`, `LPT1..9`) get a trailing `_` (Seiton addition).

### 14.4 Fetching the `.torrent` (`T1:track/feed_aggregator.cpp:ValidateFeedDownload`)

Request: `GET link` with `Accept: application/x-bittorrent, */*`, same client/UA as feeds, timeout 30 s, size cap 5 MiB. Validation (first failure wins, message shown as `Torrent download error: {message}`):

1. Status >= 400: 404 -> `File not found at {url}`; other -> `Invalid HTTP response ({code})`.
2. Body starts with `<!DOCTYPE html>` -> `Invalid torrent file: {url}`.
3. `Content-Type` (lowercased) absent -> OK; else must be one of `application/x-bittorrent`, `application/force-download`, `application/octet-stream`, `application/torrent`, `application/x-torrent`; otherwise, if a `Content-Disposition` header is present -> OK; else -> `Invalid content type: {content type}`.
4. Seiton (D-33): the body MUST parse as bencode with a top-level dictionary containing `info`, else `Invalid torrent file: {url}`; compute `info_hash` (SHA-1 of the bencoded `info` value) and store it.
5. Save to `{torrent_file_dir or <data>/torrents/<source_id>}/{sanitize_file_name(title)}.torrent` (title truncated to 200 chars). Same name + different hash -> ` (2)`, ` (3)` suffix; same hash -> reuse. After writing verify existence, else `Torrent file doesn't exist`.
6. DDoS/transport errors: 6.2 texts.

Magnets skip this step; status text `Opening magnet link for "{title}"...` vs `Downloading "{title}"...` (+ progress).

### 14.5 Hand-off and completion (`HandleFeedDownload`, `HandleFeedDownloadOpen`)

On successful hand-off: `state = HandedOff`; the item's UI state becomes `DiscardedNormal`; add `title` (+hash) to the archive (`reason='downloaded'`, or `'rule'`); status text `Successfully downloaded the torrent file.` (file) or `Found magnet link for the torrent file.` (magnet); refresh list. Then start the next job.

- **External client** (15.3): if `external.open == false` nothing is launched (the file stays saved; the item is still archived, as in Taiga where archive+discard happen before `HandleFeedDownloadOpen`).
- **qBittorrent / Transmission**: see 15.1/15.2. "Already exists in client" (duplicate hash) counts as success.
- `Download` of a batch torrent with file selection: 14.8.

### 14.6 Download dialog (search drawer, P1)

Fields: **Destination** (directory selector with suggestions: anime folder, library folders + sanitized title), for single batch torrents when the anime is FINISHED with missing episodes a switch **Smart select** ("Automatically select the missing episodes"; enabled only if exactly one torrent selected, `torrent.is_batch`, media not a movie, `episodes > 1`, `episodes_to_download` non-empty and not the whole series), a **Select files...** view (shows the file list; user unchecks files -> `Deselect` indices), and actions **Download** / **Cancel**. For API clients only; External mode shows just the destination note. Media not in the user's list is added to the list as PLANNING after a successful download (Seanime adds it, `SEA:handlers/torrent_client.go:HandleTorrentClientDownload`); in Seiton this is an explicit checkbox "Add to my list (Planning)" default on when the anime is not in the list, since MATCH-22 forbids silent list mutation (D-38).

### 14.7 Persistence, retries and queue UI

`torrent_download.state` machine: `Queued -> Fetching -> Adding -> HandedOff`; failures: transient (transport error, client unreachable, HTTP 5xx/429, DDoS challenge) -> back to `Queued` with `attempts += 1` and `next_attempt_at = now + [30 s, 2 min, 10 min, 1 h][min(attempts-1, 3)]`; after 8 transient attempts -> `Failed`. Permanent failures (404, invalid torrent, client rejected the torrent, destination invalid) -> `Failed` immediately with `last_error`. On app start: rows in `Fetching`/`Adding` reset to `Queued`; the service resumes when connectivity allows (19).

`retry_queued` for the auto-downloader (13.3): `autodl_item` rows with `downloaded=0`, not delayed, and non-empty hash+magnet whose rule is enabled are re-attempted after a run when `download_automatically` is on and the client is reachable (Seanime does this only for debrid; Seiton generalizes to the torrent client because the client may have been offline, D-39).

Queue UI (P1): a "Downloads" popover from the Torrents toolbar listing queued/failed jobs with state, attempts, error text and actions **Retry now**, **Cancel/Remove**, **Open folder**. Badge on the toolbar button with the count of jobs not HandedOff.

### 14.8 Batch file selection (`SEA:torrent_clients/torrent_client/smart_select.go`, `torrents/analyzer`)

Applies to API clients only. **Smart select** (`SmartSelect(torrent, wanted_episodes, media, destination, add=true)`):

1. Reject if media is a movie or single-episode ("smart select is not supported for movies or single-episode series") or `wanted_episodes` empty.
2. Add the magnet to the client (`destination`).
3. Poll `get_files(hash)` every 1 s up to 2 minutes until at least one file is listed; timeout -> remove torrent, error `Unable to retrieve torrent files (timeout)`.
4. Pause the torrent (failure -> remove, error).
5. Analyze: build synthetic local files from the file paths (no folders assumed beyond the torrent-internal path), force-match every file to the target media (`ForceMatch`, skips the matcher), run the hydrator so each main file gets `Metadata.Episode` (season/absolute normalization via mapping). Collect main files of the target media (`GetCorrespondingMainFiles`).
6. Duplicate check: count episode numbers that appear more than once among main files; if that count > 2 -> remove the torrent, error `failed to select files, can't tell seasons apart`.
7. Selected = main files whose episode is in `wanted_episodes`; if none or fewer than `wanted_episodes.len()` -> remove torrent, error `failed to select files, could not find the right season files`.
8. Deselect every other file (priority 0): qBittorrent `POST /torrents/filePrio` (`hash`, `id` = indices joined by `|`, `priority=0`), Transmission `torrent-set` `files-unwanted: [indices]`. On error remove the torrent.
9. Sleep 1 s, resume the torrent.

**Deselect-only** (manual selection): add, get files, pause, deselect the given indices (error -> remove torrent), resume. Remove-on-failure policy: after any failure in steps 3-8 the torrent is removed from the client (`RemoveTorrents(hash, delete files=true)`; Seiton passes `deleteFiles=false` when nothing has been downloaded, D-40).

"Get files without keeping the torrent" (drawer's file list for a magnet): add to a temp directory, wait for files, remove (`SEA:handlers/torrent_client.go:HandleTorrentClientGetFiles`); Seiton prefers parsing the `.torrent` bencode when available (14.4) and only falls back to the temporary add for magnets.

---

## 15. Client integrations (TOR-08)

```rust
#[async_trait] pub trait ClientBackend {
    async fn ensure_running(&self) -> Result<()>;                       // start executable if configured, wait <= 30 s
    async fn test(&self) -> Result<ClientInfo>;                        // version string
    async fn add(&self, req: AddRequest) -> Result<AddOutcome>;        // Added | AlreadyExists(hash)
    async fn exists(&self, hash: &str) -> Result<bool>;
    async fn list(&self) -> Result<Vec<ClientTorrent>>;                // P2 transfers panel + existing-hash set
    async fn pause(&self, hashes: &[String]) -> Result<()>;  async fn resume(..); async fn remove(&self, hashes: &[String], delete_files: bool) -> Result<()>;
    async fn files(&self, hash: &str) -> Result<Vec<ClientFile>>;      // path, index, size
    async fn set_file_priority(&self, hash: &str, indices: &[u32], priority: u8) -> Result<()>;
}
pub struct AddRequest { magnet: Option<String>, torrent_file: Option<Vec<u8>>, filename: String, destination: Option<PathBuf>, paused: bool }
```

### 15.1 qBittorrent (Web API v2; `SEA:torrent_clients/qbittorrent/*`)

- **Base URL**: `host` (default `127.0.0.1`) may include a scheme; strip a leading `http://`/`https://` and remember the scheme (`https` when present, else `http`); base = `{scheme}://{host}[:{port}]/api/v2` (port omitted when 0).
- **Auth**: `POST /auth/login` (form `username`, `password`, header `Content-Type: application/x-www-form-urlencoded`). Success: 2xx AND a `Set-Cookie` (SID) -> store in a cookie jar scoped to the base URL. (Seanime errors with "no cookies in login response" when the cookie is missing; Seiton also treats body `Ok.` with no cookie as success for localhost-bypass setups, and body `Fails.` as `invalid username or password`, D-41.) All requests go through a middleware: on HTTP 403 (except `/auth/login`, `/auth/logout`) re-login once under a mutex and retry the request with the same body; a second failure surfaces the error. `POST /auth/logout` on shutdown (optional).
- **Version/health**: `GET /app/version` (plain text like `v4.6.5`), `GET /app/webapiVersion`. `test()` = version call.
- **Add**: `POST /torrents/add` multipart/form-data. Magnet(s): field `urls` = newline-joined URIs. File: part name `torrents`, filename `{n}.torrent`, content type `application/x-bittorrent`. Options as separate form fields, only when set: `savepath`, `category`, `tags` (comma-separated), `paused` (`"true"`; qBittorrent >= 5 renamed to `stopped`, send both: `paused=true` and `stopped=true`), `skip_checking`, `rename`, `sequentialDownload`, `firstLastPiecePrio`, `upLimit`, `dlLimit`, `autoTMM` (**MUST send `autoTMM=false` whenever `savepath` is set**, otherwise qBittorrent ignores `savepath` when Automatic Torrent Management is the default; Seanime only had the `useAutoTMM` model field, D-42). Response body `Ok.` = success, `Fails.` = failure (also for duplicates on some versions: treat `Fails.` after an `exists(hash)` = true as `AlreadyExists`).
- **Exists**: `GET /torrents/properties?hash={h}` -> 200 = exists, 404 = missing; alternatively `GET /torrents/info?hashes={h}`.
- **List**: `GET /torrents/info?filter=all&category={c}&sort={added_on|name|queue}&reverse={true|false}` -> JSON array (fields used: `name, hash, num_seeds, upspeed, dlspeed, progress, size, eta, state, content_path, ratio, added_on, category`).
- **Files**: `GET /torrents/files?hash={h}` -> `[{index?, name, size, progress, priority}]` (index = array position). **Priorities**: `POST /torrents/filePrio` (`hash`, `id=0|3|5` pipe-joined indices, `priority` 0 = do not download, 1 = normal).
- **Pause/resume**: `POST /torrents/pause` (hashes joined by `|`) and if that fails `POST /torrents/stop` (v5); `POST /torrents/resume` else `/torrents/start`.
- **Delete**: `POST /torrents/delete` (`hashes`, `deleteFiles=true|false`). **Recheck**: `POST /torrents/recheck`; **Reannounce**: `/torrents/reannounce`; **Add trackers**: `/torrents/addTrackers` (`hash`, `urls` newline-joined).
- **State mapping** (`fromQbitTorrentStatus`): seeding = `queuedUP, stalledUP, forcedUP, checkingUP, uploading`; paused = `pausedDL, stoppedDL`; downloading = `downloading, checkingDL, stalledDL, queuedDL, metaDL, allocating, forcedDL`; stopped = `pausedUP, stoppedUP`; else other.
- **Start**: if `path` is empty the client is assumed running (no start attempt, `ensure_running` = `Ok`). Else `test()`; on failure, if the `qbittorrent` process is not running (exact process name `qbittorrent.exe` on Windows, `qbittorrent` elsewhere) spawn the executable at `path` (defaults if path is a directory: none; no hard-coded default path, D-3), then poll `test()` every 1 s for 30 s; success -> `Ok`, else error "could not contact torrent client, verify your settings or make sure it's running".
- **Errors** surfaced: `invalid status {status}`; connection refused -> "Could not connect to qBittorrent at {host}:{port}. Is the Web UI enabled?".

### 15.2 Transmission (RPC; `SEA:torrent_clients/transmission/*`)

- **Endpoint**: `{scheme}://{host}[:{port}]/transmission/rpc` (default host `127.0.0.1`, port 9091, `https://` prefix in host = TLS). Credentials via HTTP Basic (`Authorization: Basic`) (Seanime embeds `user:pass@` in the URL; Seiton uses the header, percent-encoding is then unnecessary). `:0` port omitted.
- **CSRF handshake**: every request carries `X-Transmission-Session-Id`; on `409 Conflict` read the response header `X-Transmission-Session-Id`, store it and retry once. `401` -> auth error.
- **Body**: `{"method": "...", "arguments": {...}, "tag": n}`; response `{"result": "success"|<error string>, "arguments": {...}}`. Anything other than `"success"` is an error with that text.
- **Methods used**:
  - Health: `session-get` -> `arguments["rpc-version"]`, `version`.
  - Add: `torrent-add` with `filename` (magnet or URL) or `metainfo` (base64 of the `.torrent`), `download-dir` (= destination), `paused` (bool). Result contains `torrent-added` or `torrent-duplicate` (both = success; duplicate = `AlreadyExists`).
  - List/exists: `torrent-get` with `fields = ["id","name","hashString","peersSendingToUs","rateUpload","rateDownload","percentDone","totalSize","eta","status","downloadDir","addedDate","isFinished"]`, optional `ids: [hashString...]` (hash strings are accepted as ids). Exists = non-empty result for `ids:[hash]`.
  - Files: `torrent-get` with `fields:["files","fileStats"]`, `ids:[hash]` -> `files[{name,length}]`.
  - Deselect files: `torrent-set` `{ids:[id], "files-unwanted":[indices]}` (and `files-wanted` to re-enable).
  - Pause/resume: `torrent-stop` / `torrent-start` `{ids:[hash...]}`.
  - Remove: `torrent-remove` `{ids:[..], "delete-local-data": bool}`.
- **Status mapping** (`fromTransmissionTorrentStatus`): status codes 0 stopped, 1 check-wait, 2 checking, 3 download-wait, 4 downloading, 5 seed-wait, 6 seeding. seeding = 5 or 6; stopped-and-finished = `stopped`; stopped-and-not-finished = `paused`; downloading = 3 or 4; else other.
- **Transmission 4.1+ note (U-4)**: newer daemons also accept JSON-RPC 2.0 (`"jsonrpc":"2.0"`, snake_case methods `torrent_add`, params `download_dir`). The classic camelCase/kebab-case API used above is retained by Transmission for backward compatibility; implement the classic protocol first and gate a JSON-RPC 2.0 variant behind `rpc-version-semver >= 6.0.0` detected via `session-get`. Not verifiable offline.
- **Start**: like qBittorrent with process names `transmission-qt(.exe)`; empty path = assume running; wait up to 30 s polling `session-get`. (`transmission-remote` CLI use from Taiga is only relevant to External mode.)

### 15.3 External application (`T1:track/feed_aggregator.cpp:HandleFeedDownloadOpen`)

Used when `client == external`. Inputs: `file` = magnet URI or saved `.torrent` path, optional `download_path` (14.3), `external.mode`, `external.path`, `external.extra_args`.

1. If `external.open` is false -> do nothing.
2. `app_path = match mode { default => "" , custom => external.path }`. If `app_path` is empty (default mode, or custom with empty path): open `file` with the OS handler: Windows `ShellExecute("open", file)` / `start`, macOS `open`, Linux `xdg-open` (Rust `open::that`); magnet URIs go to the registered `magnet:` handler. Log `BitTorrent client path is empty.`
3. Else spawn `app_path` with arguments built as an **argv array** (never a shell string). Default args: `[file]`. If a destination is known (and `use_anime_folder` is on) choose by the executable's file name (case-insensitive substring, first match in this order):

| Executable name contains | argv (before extra args) | Window |
|---|---|---|
| `aria2c` | `--dir=<path>`, `<file>` | normal |
| `deluge-console` | `add`, `-p`, `<path>`, `<file>` (Taiga quoted `\"` for deluge's parser; with argv no escaping) | hidden |
| `picotorrent` | `--save-path=<path>`, `--silent`, `<file>` | normal |
| `qbittorrent` | `--save-path=<path>`, `--skip-dialog=true`, `<file>` | normal |
| `transmission-remote` | `-a`, `<file>`, `-w`, `<path>` | hidden |
| `utorrent` | `/directory`, `<path>`, `<file>` | normal |
| other | log `Unknown BitTorrent client: {app_path}`; argv `[file]` | normal |

`extra_args` (P2) are split shell-style and inserted before the final `<file>`. Hidden window = `CREATE_NO_WINDOW` on Windows, ignored elsewhere. Spawn errors -> `Torrent download error: {os error}`. On Windows a custom path pointing to a `.bat/.cmd` is spawned directly as well: std runs it through cmd.exe with every argument escaped (magnets contain `&`, `%`), and an argument it cannot escape is a spawn error (#53). No default custom path is preconfigured (D-3). The note in the settings page (11.2) lists the supported clients.

### 15.4 Client transfers panel and active count (P2, Seanime `torrent-list`)

Optional page/popover "Transfers" showing `list()` (name, size, progress, down/up speed, ETA, status chip, seeds/peers) with per-row **Pause/Resume**, **Remove** (confirm), **Open folder** (`content_path` parent). Poll every 5 s ONLY while the panel is visible (idle CPU ~0). An optional sidebar badge (`Torrents` icon) with the downloading count polls every 5 s only when `show_active_count` is enabled (Seanime `ShowActiveTorrentCount`, default off).

### 15.5 Security and privacy

Passwords in the OS keyring; never logged. Non-loopback hosts over plain HTTP show a warning in the Clients tab ("credentials are sent unencrypted"). TLS certificates are verified by default; a per-client "Allow self-signed certificate" switch (P2) is the only bypass. Client commands are never built from feed text through a shell; `destination` must be an absolute path that exists or can be created; refuse destinations inside system directories (`C:\Windows`, `/etc`, `/usr`, `/bin`) to avoid feed-driven writes (Seiton addition).

---

## 16. Archive and history (TOR-07)

The archive is the "already handled" memory that keeps downloaded and manually discarded items from reappearing as candidates (7.7).

- **Adds** (`TorrentArchive::Add`, no-op if the exact title is present): after a successful download hand-off (any origin); "Discard" context action; toolbar "Discard marked"; auto-downloader downloads (`reason='rule'`). NOT: unchecking a row, quick-filter discards (those create filters instead), filter discards.
- **Contains**: exact case-sensitive title match (`std::find` on the vector) plus (Seiton) info hash match.
- **Size cap**: `archive_limit` (default 1000; 0 = memory-only). On insert beyond the cap the oldest rows are removed. Taiga trims only on `Save` and keeps the in-memory list growing; Seiton trims on every insert (equivalent persisted result).
- **Clear**: Settings > Cache > "Torrent history" (11.6) -> empties the archive; the current list is re-examined.
- **Archive dialog (P1)** (Torrents toolbar overflow "Archive..."): searchable list (Title, Reason, Date, Anime) with **Remove** (un-archive selected) and **Clear all**; removing an entry re-examines the feed so the item returns.
- **Export/import** with the app data export (SETTINGS backup) as a plain list; not part of the filter share string.
- The archive is independent of the auto-downloader's `autodl_item` rows (which are deleted after library scans); duplicates across both are prevented by the hash checks in 13.4.

---

## 17. Scheduling (TOR-06)

One `Scheduler` task with monotonic deadlines (`tokio::time::sleep_until`), no fixed-rate polling:

| Job | Trigger | Details |
|---|---|---|
| Feed auto-check | `auto_check` on; every `check_interval_min` minutes (10-3600) | Taiga `timer_torrents` default 60 min, counts from app start. Seiton: at startup compute `next = last_snapshot_time + interval`; if already past (or no snapshot) run 15 s after start (D-26). Changing the settings or toggling `auto_check` reschedules immediately (`UpdateIntervalsFromSettings`). Skipped (and rescheduled) when offline, when a check is in flight, or while the settings dialog is applying. Countdown text for the toolbar (`next - now`) is derived on demand; the UI ticks only while the Torrents page is visible. |
| Manual check | button, F5, sidebar re-click, `Ctrl+click` (cache only) | 9.1 |
| Auto-downloader run | `autodl.enabled`; every `autodl.interval_min` (>= 15, default 20); startup after 30 s; manual "Check RSS feed"; connectivity restored (+10 s) | 13.3 |
| Delayed-item wake-up | earliest `delay_until` among delayed items | runs only `download_delayed_items()` (no fetch) at that time (D-34) |
| Download queue | on enqueue; `next_attempt_at` of failed rows; connectivity restored | 14.7 |
| Availability monitor (P2) | every 5 min while tracked episodes exist | 12.7 |
| Housekeeping | daily + startup | snapshot LRU trim, `torrent_download` retention, notified-set cap, `.torrent` orphan report |

All jobs are cancelled on shutdown; state that matters is already in SQLite.

---

## 18. Notifications (SHELL-04, TOR-06)

### 18.1 New torrents (filter path; `T1:ui/ui.cpp:OnFeedNotify`)

Only for **automatic** checks while automatic downloads are off (8.11) and `automatic.notify` is on (before #165: `new_action == Notify`), only when `success` (any item Selected) and only for selected items not yet notified (6.5). Build:

```
found: BTreeMap<anime title, BTreeSet<episode text>>
for item in items where state == Selected:
    title = anime.preferred_title if identified else parsed.title
    low = episode_low; high = episode_high
    if anime known: low = max(low, anime.last_watched + 1)
    text = high.to_string(); if low < high { text = format!("{low}-{high}") }
    found[title].insert(text)                    // (Taiga used a sorted std::set of strings; Seiton sorts numerically by (low, high))
if found.is_empty() -> no notification
body  = for each (title, episodes): "» " + limit_text(title, 32) + episodes.map(" #" + e).join("") + "\n"    // limit_text truncates to 32 chars (no ellipsis)
body += "Click to see all."; body = limit_text(body, 255)
title = "New torrents available"; icon info, no sound
click -> focus the window and navigate to the Torrents page
```
With automatic downloads on, the check downloads instead and 18.4 applies.

### 18.2 Auto-downloader

After a non-simulated run with `handled = downloaded + queued > 0` and `autodl.notify`: title "Auto Downloader"; body `"{n} {episode|episodes} {has|have} been downloaded."` when `download_automatically`, else `"{n} {episode|episodes} {has|have} been added to the queue."` (pluralized on `n == 1`). Delayed items produce no toast.

### 18.3 Other

Torrent download failures: status bar text (9.6) and, when the app is in the background, an OS notification "Torrent download error: {message}" (P2). Client offline: one toast per session "Cannot reach {client}; downloads are queued." All OS notifications go through `seiton-platform` (`notify-rust` / WinRT).

### 18.4 Automatic downloads (#165)

When a check (or a waiting release coming due, 8.11.2) downloads episodes and `automatic.notify` is on: title "New episode downloading" (one) or "{n} new episodes downloading"; body the episodes as "Title · 19", one per line, limited to 255 characters. Kind `NewTorrents`: clicking opens the Torrents page. Waiting releases produce no toast until they download.

---

## 19. Offline behaviour (DATA-09)

Offline is a normal state, not an error. Connectivity comes from the app-level `Connectivity` service; per-host request failures also mark the *feed host* unreachable independently (a local qBittorrent works while the internet is down).

| Feature | Offline behaviour |
|---|---|
| Torrents page | Renders the last snapshot examined against current local data (7.8). Chip "Offline - showing cached feed from {time}" (or "Stale" when online but the last attempt failed). "Check new torrents" attempts the request anyway (a failure shows the error string and keeps the cache; it never blanks the list). |
| Auto-check timer | Skipped while offline; runs once on reconnect if overdue (jitter 5-20 s). |
| Filters, presets, wizard, import/export | Fully local. `local_episode_available` and list elements use local data. |
| Archive, discard, marks | Local. |
| Downloads | Enqueue always works (persisted). Magnets to a local client or the OS handler run offline (no network needed by Seiton). `.torrent` fetches need the source host: the job stays `Queued` (`next_attempt_at` per 14.7) and resumes on reconnect. External handler open needs nothing. API client reachable but internet down: allowed. |
| Feed search / smart search | Uses cached result for the same key regardless of TTL (12.3) with an "offline" banner; otherwise "You're offline. Search results need a connection." |
| Auto-downloader | No fetch; delayed-item promotion and manual queue "Download" (magnet to a local client) still work; the run summary shows "waiting for connection". |
| Availability monitor | Uses cached feeds only; never network. |
| Notifications | None generated while offline (no new data). |
| Queue durability | `torrent_download` and `autodl_item` survive restarts and crashes (SQLite WAL); nothing is cleared silently; killed-in-flight jobs restart from `Queued`. |
| Metadata (titles, progress) | From the anime cache (DATA-10); identification works fully offline against cached anime; mapping-based absolute redirects work when the mapping is cached, otherwise fall back to the raw parsed number (and `allow_sequels` redirect is skipped). |

Connectivity flips MUST NOT fire duplicate work: coalesce triggers (feed check, autodl run, queue drain) into single runs with 5 s debounce.

---

## 20. Format-string variables and functions (TOR-15)

Used by: filter condition **values** (8.5), the anime-folder subfolder template (14.3.1), and the episode notification format (SET-ADV-02; shared engine). Engine = Taiga's `atf` (`T1:base/atf.cpp`) plus `T1:taiga/script.cpp:ReplaceVariables`. Implement as `format::replace(template, &FieldMap) -> String`.

### 20.1 Pipeline (`atf::Replace`)

1. **Variables**: scan for `%name%`; if `name` is a known variable: if its value is `None` remove the whole `%name%`; else substitute the value after **escaping** the characters `$ , ( ) % \` with a leading backslash (`EscapeEntities`) so values cannot inject syntax; continue scanning after the inserted text. Unknown `%x%` is left as-is and scanning resumes after its closing `%`. A lone `%` stays.
2. Replace the two-character sequences `\n` (backslash, n) with a newline and `\t` with a tab.
3. **Functions**: repeatedly find the innermost/last `$name(...)` (non-escaped `$`; nested parentheses counted; a backslash skips the next character) and replace it with the function result (below); loop until none remain.
4. **Unescape**: `\\` -> `\`; a backslash before any other character is dropped (the character stays).
5. Collapse `\n\n` -> `\n` until stable; collapse two spaces -> one until stable; trim `\t \n \r` and space from both ends.

Parameters are split on commas not preceded by a backslash. All functions with zero parsed parameters return `""`. "true" is the literal string `true`; "false" is the empty string; a condition is true if non-empty.

### 20.2 Functions

| Function | Semantics (from `atf.cpp:EvaluateFunction`) |
|---|---|
| `$and(a,b,...)` | `true` if every argument is non-empty, else empty |
| `$or(a,b,...)` | `true` if any argument is non-empty |
| `$not(a)` | `true` if `a` is empty (or no argument) |
| `$if(c)` | returns `c`; `$if(c,t)` returns `t` when `c` non-empty else empty; `$if(c,t,e)` returns `t` or `e` |
| `$if2(a,b)` | `a` if non-empty else `b` |
| `$ifequal(n1,n2,t)` / `$ifequal(n1,n2,t,e)` | string equality (exact) -> `t` else empty / `e` |
| `$equal(x,y)`, `$gequal`, `$greater`, `$lequal`, `$less` | if both numeric strings (`IsNumericString`: all digits) compare as ints (`atoi`), else case-insensitive string compare (`wcsnicmp`, first 260 chars); result `true` or empty |
| `$len(s)` | length in characters |
| `$lower(s)`, `$upper(s)` | case conversion |
| `$num(n,len)` | left-pad `n`'s text with `0` to `len` |
| `$pad(s,len,chars)` | left-pad with the repeating `chars` (default space) to `len` |
| `$cut(s,len)` | first `len` chars (if `0 <= len < s.len`) |
| `$replace(a,b,c)` | replace all occurrences of `b` in `a` with `c` (repeats until no more occurrences: mind `c` containing `b`); with 2 args `c = ""` |
| `$substr(s,pos,n)` | substring from `pos`, `n` chars (only if `pos <= len`) |
| `$triml(s[,chars])`, `$trimr(s[,chars])` | trim whitespace or the given character set from left/right |

### 20.3 Variables (`T1:taiga/script.cpp`)

Names: `animeurl audio checksum episode file folder group id image manual name notes playstatus resolution rewatching score season status title total user version video watched`. Torrent-context values (`episode` = the examined item's parsed/identified data; `anime` = identified anime or none):

| Variable | Value |
|---|---|
| `title` | anime preferred title if identified, else `parsed.title` |
| `watched` | `anime.last_watched` (empty if unidentified; `0` shown as empty by `TranslateNumber(x, "")` when 0 or unknown) |
| `total` | `anime.episode_count` (empty if unknown/0) |
| `score` | user score in the user's format (empty if none) |
| `season` | season string of the start date (`Spring 2024`, `Unknown`) |
| `id` | AniList id |
| `image` | cover image URL |
| `status` | `MyStatus` int as text |
| `rewatching` | rewatching flag as text |
| `notes` | user notes |
| `animeurl` | `https://anilist.co/anime/{id}` |
| `name` | episode title (parsed `episode_title`) |
| `episode` | `episode_high` with leading zeros trimmed |
| `version` | `release_version` |
| `group`, `resolution`, `video`, `audio`, `checksum` | parsed release group / resolution raw / video terms joined by space / audio terms / CRC |
| `file` | parsed filename with extension |
| `folder` | empty (torrents have no folder) |
| `user` | current AniList username |
| `playstatus` | `stopped` (playback state; meaningless here) |
| `manual` | unset (`is_manual` false) |

`TranslateNumber(value, default)`: returns `default` ("") when `value` is 0 or negative/unknown, else the decimal. In filter values `%watched%` therefore becomes an EMPTY string for anime with 0 progress, which makes the numeric guard (`value.is_empty()` -> not numeric, 8.5) fall to the text branch: e.g. `Episode number <= %watched%` with progress 0 compares `"1" <= ""` as text: false. (Consistent with Taiga; do not "fix": tests rely on it.) `%total%` empty for unknown counts likewise.

Folder-only extras (P2): `%romaji%`, `%english%`, `%native%`, `%year%` (14.3.1).

---

## 21. Edge cases and error handling catalogue

1. **Duplicate items in a feed** (same hash/guid): keep first; both pass `same_item` in the prefer scan.
2. **Same title twice in the archive**: unique constraint, insert ignored.
3. **Anime deleted from list while filters reference it**: `anime_ids` entries stay; `TranslateValue` shows `id (?)`; the scope still matches by id. Filter list shows `N anime` unchanged. Editing removes unknown ids on Finish (they are not selectable).
4. **Filter references removed enum values / bad shortcodes**: import rejects (8.8); DB CHECK constraints prevent them.
5. **Feed with thousands of items**: capped to 2000 (5.3); examine complexity is O(items x filters + weak-prefer O(items^2) worst case); guard: skip the sibling scan when a filter matched more than 500 items (log once) or index siblings by `(media_id, episode_range, group)` bucket (recommended implementation: build a HashMap key of the three identity fields when none of them is in the filter's conditions).
6. **Unparsable title** (empty parse): unidentified, category Anime (or Other if extension invalid), title column shows the raw title in group Other.
7. **Episode 0 / specials / OVA**: parsed as-is; identification per matcher; `episode_number` element returns total when the first number is 0 (quirk).
8. **Huge episode numbers** (year-like `2024`): `is_valid_episode_number` rejects out-of-range when the count is known.
9. **Batch with range `01-12`**: category Batch; `episode_high` 12 -> `new_episode` true if > watched; never auto-downloaded by rules (13.6.6).
10. **v2 releases**: `release_version` 2 with `episode_number` unchanged; "Prefer new versions" (weak prefer `version > 1`) discards same-episode same-group v1 items.
11. **Feed items without pubDate**: sorted last in date sort; `release_date` download sort places unknown dates last (ascending) / first (descending).
12. **Non-UTF-8 or entity-heavy titles**: lossy decode; entity decode twice only where Taiga does (5.3).
13. **Magnet with only info hash**: allowed; `dn` missing -> title from item.
14. **`.torrent` filename collisions / illegal chars**: 14.4.
15. **Destination not writable / missing drive**: the job fails with `destination invalid` (permanent) and the queue continues; the message names the path.
16. **Client accepts but torrent is a duplicate**: success (`AlreadyExists`), still archived.
17. **Clock skew / future pubDate**: displayed as-is; no logic depends on it except sorting and the availability monitor's 24 h window (which uses schedule data, not pubDate).
18. **Cloudflare challenge pages**: detected by status/`Server` header or HTML body; message per 6.2; never retried more than once per interval.
19. **Filter list edited while a check is in flight**: the examine step uses a snapshot of filters taken when the response is processed; settings apply on OK only.
20. **Very long titles/descriptions**: UI truncates (255 description chars, ellipsis in UI cells); storage untouched.
21. **Auto-downloader and manual download race**: `existing_hashes` plus the `download_torrent` re-check (13.8) prevent double adds; duplicate adds are harmless at the client.
22. **Rule references a media with no episode count** (`current == -1`): `episode > current` guard passes (13.6.6); `recent` type relies on progress and the library index.
23. **Season 0 / specials via rules**: `season_numbers = [0]` is not > 1, treated as no season; ep numbering as given.
24. **Two feeds produce the same torrent (hash)**: merged (first source wins); UI shows the first source's name.
25. **Time zones**: `pub_date` stored UTC; display local; airing-date validation uses local calendar day + 1-day slack.
26. **Locale**: numeric parsing uses ASCII digits only (`atoi`-like), independent of locale.
27. **Regex safety** (profile conditions): compile with size limit (1 MiB) and timeout-free RE2-style engine (`regex` crate); invalid regex logged once per profile and treated as non-matching.
28. **Security**: never execute anything derived from feed text; file names sanitized; URLs http/https/magnet only (`file:`, `javascript:` rejected for `info_link`/`link`).

---

## 22. Test plan

Layout: `crates/torrent/tests/{fixtures/*.xml, fixtures/*.json, filter_eval.rs, filter_apply.rs, feed_parse.rs, examine.rs, autodl_match.rs, autodl_run.rs, search.rs, clients_qbit.rs, clients_transmission.rs, external_args.rs, format.rs, share_string.rs}`. Pure tests run with `cargo test -p seiton-torrent --no-default-features`; client tests use a local mock HTTP server (`wiremock`) under the `net` feature. Taiga has **no** automated tests (`taiga/` contains none), so Taiga behaviours are pinned by the fixtures below, derived line-by-line from the cited source; Seanime fixtures are ported from its Go tests (paths given).

Unless stated, "Show A" = `media_id 1`, MyStatus Watching, airing status Airing, type TV, 12 episodes, start `2024-04-06`, watched 3, library has episodes 1-2. "Show B" = id 2 Plan to watch, Airing, watched 0. "Show C" = id 3 Dropped. "Show D" = id 4 On hold, watched 2, 12 eps. Unidentified item = no media.

### 22.1 Filter engine (`filter_eval.rs`, `filter_apply.rs`)

**Element/operator rows** (item title `[SubsPlease] Show A - 04 (1080p).mkv`, group `SubsPlease`, resolution `1080p`, ep (4,4), v1, size 1_400_000_000, Show A):

| # | Condition | Element string | Result | Why |
|---|---|---|---|---|
| 1 | `file_title contains 1080P` | title | true | case-insensitive |
| 2 | `file_title beginswith [subsplease]` | title | false | begins/ends are case-sensitive |
| 3 | `file_title beginswith [SubsPlease]` | title | true | |
| 4 | `file_title endswith .MKV` | title | false | |
| 5 | `file_title endswith .mkv` | title | true | |
| 6 | `episode_group equals subsplease` | `SubsPlease` | true | equals is case-insensitive |
| 7 | `episode_group notequals subsplease` | | false | |
| 8 | `episode_number le %watched%` | `4` vs `3` | false | numeric |
| 9 | same with watched 4 | `4` vs `4` | true | |
| 10 | same with watched 0 | `4` vs `""` | false | `%watched%` empty -> not numeric -> text compare `"4" <= ""` false |
| 11 | numberless batch, total 12: `episode_number equals %total%` | `12` vs `12` | true | numberless -> anime.episode_count |
| 12 | `episode_version gt 1` | `1` | false; with v2 -> true | |
| 13 | `user_status equals 1` | `1` | true; unidentified item: `0` -> false | |
| 14 | unidentified: `user_status equals 0` | `0` | true | NotInList default |
| 15 | `local_episode_available equals True`, ep 2 | `1` | true | "True" special-case |
| 16 | same, ep 4 | `0` | false | |
| 17 | `local_episode_available notequals True`, ep 4 | | true | |
| 18 | `local_episode_available equals False`, ep 4 | `0` vs atoi("False")=0 | true | |
| 19 | `file_size gt 100 MiB` | `1400000000` vs 104857600 | true | |
| 20 | `file_size lt 100 MiB`, size 0 | 0 < 104857600 | true | unknown size compares as 0 |
| 21 | `file_size ge 100` (no unit) | vs 100 bytes | true | |
| 22 | `episode_video_resolution ge 720p`, resolution `1920x1080` | 1080 vs 720 | true | |
| 23 | `episode_video_resolution equals 1080p`, resolution `` | 0 vs 1080 | false | |
| 24 | `episode_video_resolution equals 1080p`, resolution `1080p` | | true | |
| 25 | `episode_video_type contains ""` on empty terms | `""` | false | empty haystack -> -1 even for empty needle |
| 26 | `episode_video_type notcontains ""` on empty terms | | true | |
| 27 | `episode_video_type contains x264` on `x264 AAC` | | true | |
| 28 | `meta_date_start lt 2024-07-01` | `2024-04-06` | true | text compare |
| 29 | same on unidentified item | `""` | true | `"" < "2024..."` |
| 30 | `meta_id equals 1` / unidentified | `1` / `0` | true / false | |
| 31 | `file_category equals batch` on a Batch item | | true | case-insensitive |
| 32 | Match All with zero conditions / Any with zero | | true / false | |
| 33 | `meta_type equals 1`, `meta_status equals 2` | | true, true | |
| 34 | `user_tags contains foo` with notes `Foo bar` | | true | |
| 35 | `file_description contains x` uses the tidied description | | | |

**Scenario 1: default presets** (list = presets 5-10 in order). Feed (identified as shown):

1. `[SubsPlease] Show A - 04 (1080p)`; 2. `[Erai-raws] Show A - 04 (720p)`; 3. `[SubsPlease] Show A - 04 (720p)`; 4. `[SubsPlease] Show A - 03 (1080p)`; 5. `[SubsPlease] Show B - 01 (1080p)`; 6. `[SubsPlease] Show C - 07 (1080p)`; 7. `[Group] Unknown Show - 01 (1080p)` (unidentified); 8. `[SubsPlease] Show D - 05 (1080p)`.

Expected states: 1 Selected, 2 Selected, 3 DiscardedNormal (weak-prefer sibling of 1: same anime, episode, group, resolution mismatch), 4 DiscardedNormal (Selected by "watching" then overridden by "watched" discard), 5 Selected (airing planned), 6 DiscardedNormal (dropped), 7 DiscardedInactive (not-in-list + deactivate), 8 Blank. Sorted order after the stable state sort: `[1, 2, 5, 8, 3, 4, 6, 7]`. Item 2 stays Selected because siblings must share the release group.

**Scenario 2: strong prefer** (defaults + `Prefer/All group equals Erai-raws`, scope [1]): items 1 -> DiscardedNormal (Selected earlier, unmatched -> discarded), 2 Selected, 3 DiscardedNormal, 4 DiscardedNormal; items of Show B unchanged.
**Scenario 3: weak prefer keeps the only candidate**: feed `[SubsPlease] Show A - 04 (720p)` alone with preset 10 -> Selected.
**Scenario 4: archive**: item 1's title in the archive -> DiscardedNormal even though Selected; by info hash likewise.
**Scenario 5: options**: discard filter with Deactivate -> DiscardedInactive; Hide -> DiscardedHidden (absent from the visible list, sorted last).
**Scenario 6**: `filters_enabled=false` -> nothing Selected, archive filter still applies.
**Scenario 7 (order)**: `[Select X, Discard X]` -> Discarded; `[Discard X, Select X]` -> Discarded (select skipped on discarded item).
**Scenario 8 (scope)**: Select filter scoped to [2] selects only Show B items and ignores unidentified items.
**Scenario 9 (prefer identity)**: a Prefer filter with an `episode_group` condition ignores the group identity check when scanning siblings (same anime + episode, different groups -> the non-matching group's item is discarded when a matching one exists).
**Scenario 10 (re-examine idempotence)**: `examine(examine_input)` twice gives identical states; re-examine after `Mark` overrides restores marks by `ItemKey`.

**Helper tests:** `set_fansub_filter(1,"SubsPlease","")` on empty list -> one filter `[Fansub] Show A` (Prefer/All/Default, enabled, `episode_group equals SubsPlease`, scope [1]); again with `("Erai-raws","1080p")` -> same filter mutated (group replaced, resolution condition appended, count stays 1); again with `("Erai-raws","720p")` -> resolution value replaced; with `("", "")` -> filter removed, returns true; a second `("","")` -> false; multi-anime filter scope [1,2] with a group condition: `set_fansub_filter(1,"X","")` removes 1 from the scope and returns true; with `"X"` non-empty creates a new single-anime filter for 1 leaving the multi filter scoped to [2]; unknown media with non-empty group -> false. `fansub_groups(1)` over two filters returns both values in filter order. `add_discard_filter(1)` -> name `Discard "Show A"`, Discard/All/Default, `meta_id equals 1`, empty scope; second call is a no-op (D-16); unknown media -> false.

**Serialization tests:** round-trip of the six default presets through Taiga XML, Seiton JSON and the share string; a hand-built Taiga XML with `enabled` missing (-> enabled, D-20) and a foreign file lacking `service="anilist"` (anime ids dropped, Prefer filters become disabled); invalid shortcode -> rejected with warning. Share string decode failures: empty string, base64 garbage, magic `TAX`, version 2, truncated header, `data_size = 0`, inflated size mismatch, corrupt zlib stream. Encode then decode a >65535-byte XML must fail gracefully (`FilterError::TooLarge`) and offer file export.

### 22.2 Feed parsing (`feed_parse.rs`, fixtures in Appendix A)

- Each Appendix A fixture asserts kind detection, extracted fields, tidied description, `pub_date`, hash/magnet, and category hint.
- RSS edge cases: item with only description (kept), item with neither title nor description (dropped), `isPermaLink` absent (= true), repeated namespace elements, BOM, CDATA, empty channel, HTML block page -> `HtmlResponse`, non-RSS root -> `NotRss`, 2001 items -> 2000 kept, duplicated items deduped.
- `between()` rows: `between("Size: 1.4 GB<br>","Size: ","<")="1.4 GB"`; `between("x<b>1</b>","<b>","<")="1"`; `between("Comment: hi","Comment: ","")="hi"`; `between("none","Comment: ","")=""`.
- Description tidy: `"<p>a</p><p>b</p>"` -> `"a | b"`; `"a<br/>\n\nb<br />c"` -> `"a | b | c"`; multiple spaces collapsed; `<br>` handled (D-9).
- `parse_size` rows: `"1.4 GiB"`=1503238553, `"1.4 GB"`=1400000000, `"700 MiB"`=734003200, `"10 MiB"`=10485760, `"1 TiB"`=1099511627776, `"2.5 KB"`=2500, `"512"`=512, `""`=0, `"abc"`=0, `"1.4 G"`=1 under Taiga semantics / 1503238553 with D-10. `format_size`: 1503238553 -> `1.4 GiB`, 734003200 -> `700.0 MiB`, 1023 -> `1023 bytes`, 1024 -> `1.0 KiB`, 0 -> `0 bytes`.
- `resolution_height` rows: `1080p`->1080, `720p`->720, `576p`->576, `1920x1080`->1080, `1280x720`->720, `1080`->1080, `720`->720, `480`->480, `576`->0, `4k`->0, `HD`->0, `x1080`->0, `1080P`->0 (case-sensitive `p`), `1920x1080p`->0.
- `extract_info_hash`: 40-hex (any case) -> lowercase; 32-char base32 -> hex; missing `xt` -> None. `build_magnet` percent-encodes `dn` and trackers.
- Dates: `Fri, 29 Mar 2024 16:35:00 -0000`, `Fri, 29 Mar 2024 16:35:00 GMT`, `29 Mar 2024 16:35:00 +0900`, garbage -> None.

### 22.3 Examine (`examine.rs`)

Golden snapshots (`insta`): for each Appendix A feed produce `Vec<ExaminedItem>` summaries (title, media, episode, category, state) with a fixed `AnimeLookup` fixture. Categorization rows:

| Title | Extension/feed category | Category |
|---|---|---|
| `[SubsPlease] Show A - 04 (1080p).mkv` | | Anime |
| `[Judas] Show A (Season 1) [1080p] (Batch)` | | Batch (`BATCH`) |
| `[Group] Show A - 01-12 [1080p]` | | Batch (range) |
| `[Group] Show A Vol.1 [BD 1080p]` | | Batch (volume) |
| `[Group] Show A - NCOP1 (1080p).mkv` | | Other (invalid type) |
| `[Group] Show A OST [FLAC].flac` | ext `flac` | Other |
| any | feed_category `Anime - Batch` | Batch (case-sensitive "Batch") |
| any | AniDex description with ` Batch ` | Batch (hint) |
| `[Group] Show A [Complete] [1080p]` | | Batch with D-5 (no single episode) |
| `[Group] Show A - 04v2 [720p]` | | Anime, version 2 |

Identification acceptance (against the matching crate, fixtures with hand-built media): Frieren `[SubsPlease] Sousou no Frieren - 12 (1080p) [ABCD1234].mkv` -> 154587 ep 12; `[Erai-raws] Oshi no Ko 2nd Season - 03 [720p][Multiple Subtitle] [ENG][FRE]` -> S2 ep 3; `[SubsPlease] Oshi no Ko - 16 (1080p)` -> S2 ep 3 via mapping offset 13; unknown title -> None; a title that matches a media whose airing date is in the future -> rejected; episode 30 for a 12-episode show with no redirect -> rejected; single-episode movie without number -> accepted; `NCOP` -> rejected by type.

### 22.4 Auto-downloader matching (`autodl_match.rs`) - ported from Seanime

Mock providers replace the extension runtime; `metadata offset` is injected.

**`TestComparison`** (`SEA:library/autodownloader/comparison_test.go`): media `id 166531`, romaji `[Oshi no Ko] 2nd Season`, english `Oshi no Ko Season 2`, 13 episodes, TV; rule: groups `[SubsPlease, Erai-raws]`, resolutions `[1080p]`, `Likely`, `Recent`, comparison title `[Oshi no Ko] 2nd Season` (progress 0, mapping offset 13). Rows `(name, title_ok, season_episode_ok, strict_season)`:

1. `[Erai-raws] Oshi no Ko 2nd Season - 03 [720p][Multiple Subtitle] [ENG][FRE]`, true, true, true
2. `[SubsPlease] Oshi no Ko - 16 (1080p)`, true, true, true (absolute -> 3)
3. `[Erai-raws] Oshi no Ko 3rd Season - 03 [720p][Multiple Subtitle] [ENG][FRE]`, true, **false**, true
4. row 1 with `strict_season=false`: true, true
5. row 2 with false: true, true
6. row 3 with false: true, **true**

**`TestComparison2`** (Dandadan additional terms; media romaji `DANDADAN`, english `Dandadan`, 12 eps, rule comparison title `Dandadan`, `Likely`): title match true for all; additional-terms result:

| Torrent name | additional_terms | Result |
|---|---|---|
| `[Anime Time] Dandadan - 04 [Dual Audio][1080p][HEVC 10bit x265][AAC][Multi Sub] [Weekly]` | `[]` | true |
| same | `["H265,H.265, H 265,x265", "10bit,10-bit,10 bit"]` | true |
| `[Raze] Dandadan - 04 x265 10bit 1080p 143.8561fps.mkv` | same two entries | true |
| same | plus `"AAC"` | false |

**`TestComparison3`**: media romaji `Dandadan`, english `DAN DA DAN`, 12 eps: `[Salieri] Zom 100 Bucket List of the Dead - S1 - BD (1080p) (HDR) [Dual Audio]` -> title false, season/episode false.

**`TestIsConstraintsMatch`**: `min_seeders 5`: seeders 10 pass, -1 pass, 2 fail; `min_size "1KB"`: size 2048 pass, 0 pass, 512 fail; `max_size "2KB"`: 1024 pass, 3072 fail.
**`TestIsExcludedTermsMatch`**: `[]` pass; `["French"]` with `One Piece - 1000 - French` fail; with `- English` pass; with `- french` fail.
**`TestIsResolutionMatch`**: (`1080p`,[1080p]) true; (`720p`,[1080p,720p]) true; (`480p`,[1080p,720p]) false; (`480p`,[]) true; (`1080P`,[1080p]) true; plus empty parsed resolution with a non-empty list -> false; **bug-fix rows** (D-11): (`576p`,[`360p`]) false, (`360p`,[`360p`]) true.
**`TestGetRuleProfiles`**: rule profile 1 + globals 2,3 -> [1,2,3]; no profile -> [2,3]; profile 2 which is global -> [2,3] (no duplicate).
**`TestIsEpisodeAlreadyHandled`**: library files: media1 eps 5,6; media2 ep 1; media21 ep 1. Queue: (rule1,media1,ep7), (rule1,media1,ep8), (rule2,media1,ep8), (rule1,media10,ep42,delayed), (rule3,media20,ep13), (rule5,media20,ep1). Rows `(episode, offset, rule, media) -> handled`: (5,0,1,1) true; (7,0,1,1) true; (8,0,3,1) false; (10,0,1,1) false; (5,0,1,99) false; (42,0,1,10) false (delayed); (13,12,1,2) true; (13,12,3,20) true; (14,12,3,20) false; (13,12,4,21) true; (13,12,5,20) true.
**`TestCalculateCandidateScore`**: one profile, `1080p` +15, minimum 10, name `[SubsPlease] One Piece - 1000 (1080p) [ABCD].mkv` -> score 15, required 10.
**`TestSelectBestCandidate`**: scores 10/25/15 -> the 25; equal 20 with seeders 50/150/100 -> 150; single.
**`TestReleaseGroupMapping`** and **`TestReleaseGroupInheritanceMap`** (5 rows) as in the Go tests: `SubsPlease` -> `{1080p, 4k}`; `Erai-Raws` -> `{720p, 4k}`; inheritance rows (own resolutions win; global inherited; ignored when explicit; specific + global combine = `{2160p,720p,1080p}` as a set).
**`TestTorrentScoring`** (5 rows): preferred fansub `SubsPlease, Erai-raws` +50 & `1080p` +20 (min 60) -> 70 ok; batch penalty `Batch, Dual-Audio, Dub` -100 with `1080p` +30 (min 10) -> -70 fails; regex `(BD|Blu-?ray|BDRip)` +100 & `HEVC, x265` +20 (min 110) -> 120 ok; global 1080p +20 plus encoder profile `Nippon-Yasan, MTBB` +40 (min 50) -> 60 ok; regex `v[2-9]` +15 & 1080p +10 (min 20) on `... - 01v2 (1080p).mkv` -> 25 ok.
**`TestTorrentRanking`** (4 rows): FLAC/BDRip archival profile picks the CoalGirls BDRip; codec profile (`HEVC...` -500) picks the SubsPlease AVC release; `Dual Audio` +150 picks EMBER; `v2` +100 picks `01v2`.
**`TestIsProfileValidChecks`** (5 rows): valid standard release (min seeders 100, min size 500MB, require `1080p`); low seeders fail; blocked group `SubsPlease` fail; missing required `AV1` fail; undersized 150000000 vs min 500MB fail.
**`TestDelayIntegration`** (5 rows, adapted to Seiton's in-memory store): standard (no delay) -> 1 queued (`download_automatically=false`), not delayed; delay 10/skip 50 with score 10 -> delayed item with magnet; score 100 (skip 50) -> downloaded/not delayed; expired delayed item -> promoted; upgrade of a non-expired delayed item by a higher-scoring candidate (hash, magnet, score updated, still delayed, `delay_until` unchanged). Extra Seiton rows for D-32: delay 10 with `skip_delay_score 0` and score 10 -> delayed (not immediate); `skip 5`, score 10 -> immediate.
**`StringToBytes`** (`SEA:util/parsing_test.go`): `1GB`=1073741824, `1 GB`, `1.5 GB`=1610612736, `1 GiB`=1073741824, `500MB`=524288000, `500 MiB`, `100KB`=102400, `1024 B`=1024, `""`=0, `invalid` -> error.
**`NormalizeResolution`** (`SEA:util/comparison/filtering_test.go`): `1080p`, `1080P`->`1080p`, `1920x1080`->`1080p`, `4k`->`2160p`, `2160p`, `720p`, `540p`, `480p`, `Unknown`->`Unknown`, `1080`->`1080p`. **`ExtractResolutionInt`**: `4K`,`4k`,`2160` -> 2160, `1080`, `720`, `480`, `This is a test` -> 0; plus D-11 rows.
**Title "likely" unit rows:** torrent `[Erai-raws] Oshi no Ko 3rd Season - 03` vs comparison `[Oshi no Ko] 2nd Season` -> true (Levenshtein 0 on base); `Contains` with comparison title `Oshi no Ko 2nd Season` against `[Erai-raws] Oshi no Ko - 03` -> false; ordinal helper rows `1st,2nd,3rd,4th,11th,12th,13th,21st,22nd,101st`.
**Sorensen-Dice** rows (validate against adrg output, U-2): `("Dandadan","DANDADAN")`=1.0; `("Zom 100 Bucket List of the Dead","Dandadan")` < 0.8; `("a","a")` and `("","")` behaviour documented by test.

### 22.5 Search (`search.rs`) - ported from Seanime

- **`TestShouldSearchBatch`** (`SEA:torrents/autoselect/search_test.go`): finished, ended > 2 weeks ago -> true; ended exactly 2 weeks ago -> true; < 2 weeks ago -> false; ended yesterday -> false; finished with no end date -> true; partial end date (no day) -> true; airing -> false; movie finished -> false; old finished -> true.
- **`validate_batch_results`**: empty -> false; max seeders 15 -> true; 3 torrents with 1 seeder -> true; 2 torrents with 14 -> false.
- **Search flow** (`repository_test.go`): simple fallback with unknown provider id uses the default provider; results `[hash-2(10), best(1, IsBest), hash-2 duplicate(99), 720p(no hash, seeders 20)]` -> 3 torrents ordered `[best, 720p (info_hash := name), hash-2 with seeders 10]`; metadata map has 3 entries; simple search does not request previews; cache key/TTL rows (`SearchCacheTTL`): empty result or smart-with-previews-empty -> 1 min; RELEASING with previews or `skip_previews` -> 5 min; finished -> 30 min (`GcTime`); `fresh` bypasses the cache; smart search on a provider without smart support -> error for the main provider, falls back to simple for secondary providers; only main-provider errors fail the search.
- **Resolution fallback** (`autoselect/search_test.go`): resolutions `[1080p]` single call; `[1080p,720p]` first succeeds -> one call; first empty -> second call; all empty -> error `no torrents found with any resolution`; no resolutions -> one call with empty resolution; batch search invalid -> retry non-batch; multiple providers dedupe by hash.
- **Preview logic**: multi-number title `01-12` for a 12-episode show -> batch; single number equal to requested -> preview with episode; absolute number (13 for requested 1 with offset 12) -> `is_probably_same_episode` true; movie w/o number -> episode 1.
- **Query builders**: `build_season_query("Mushoku Tensei II Part 2", 2)` -> `(mushoku tensei S02 | mushoku tensei S2 | mushoku tensei Season 2)` (base from normalization test `Mushoku Tensei II Part 2` -> base `mushoku tensei`); `build_part_query(..., 2)` -> `( ... Part 2 | ... Part II)`; `sanitize_for_search("Re:Zero (2nd) [x]")` -> `Re:Zero 2nd x`; `clean_media_title("Steins;Gate 0 - Test (TV)")` -> `SteinsGate 0 Test TV`; smart titles for `["Bungou Stray Dogs 5th Season","Bungou Stray Dogs"]` -> season 5; prefix rule (`Sword Art Online: Alicization` -> also `Sword Art Online`, length >= 5).
- **Missing episodes** (`entry_download_info_test.go` semantics): 12-episode finished show, progress 3, library {4,5} -> `[6..12]`, `can_batch` true, `batch_all` false; not-yet-released -> empty; airing show with `next_airing.episode = 8`, progress 5 -> `[6,7]`; COMPLETED status -> progress treated as 0.

### 22.6 Clients and download pipeline (`clients_*.rs`, `download.rs`)

- **qBittorrent mock**: login 200 + `Set-Cookie: SID=x` succeeds; login 200 `Fails.` -> auth error; a request returning 403 triggers exactly one re-login and one retry; `add` multipart contains `urls`, `savepath`, `autoTMM=false`, `category`, `tags`, `paused`/`stopped`; `.torrent` upload uses part name `torrents`; exists via 200/404 on `properties`; state mapping table (all 17 qBit states -> Downloading/Seeding/Paused/Stopped/Other); pause falls back to `stop` when `pause` fails; `filePrio` payload `id=0|2|5&priority=0`; connection refused -> friendly error.
- **Transmission mock**: first call returns 409 + `X-Transmission-Session-Id`, second succeeds; auth 401; `torrent-add` result `torrent-added` and `torrent-duplicate` both success (duplicate -> AlreadyExists); `torrent-get` with hash ids; status mapping (0..6 with `isFinished` combinations); `files-unwanted`; `session-get` version.
- **External args** (`external_args.rs`): table-driven for every executable-name row in 15.3, case-insensitive (`C:\Tools\QBITTORRENT.exe`), unknown client, empty path -> OS open; path with spaces and trailing separator stripped; extra args placement; hidden-window flag.
- **Download service**: FIFO order and sorting by `(media_id, episode)`; magnet vs file selection; `.torrent` validation rows (404, 500, `<!DOCTYPE html>`, bad content-type accepted with `Content-Disposition`, non-bencode body); filename sanitizing/collision; resume after crash (rows in `Fetching` reset); retry/backoff schedule; permanent vs transient classification; duplicate enqueue suppressed; after success archive + state; queue continues after a failed job (D-36).
- **Destination**: anime folder exists -> used; folder missing -> fallback; fallback + subfolder created; anime folder assignment only after success (D-37); template `%romaji%`; sanitizing (`<>:"/\|?*`, trailing dot).
- **Smart select** (analyzer fixtures from `SEA:torrents/analyzer/analyzer_test.go`): files `[Seanime] Example Show - 01.mkv` (main ep 1), `... - OVA.mkv` (special S1), `[Seanime] Other Show - 01.mkv` (other media), `... - 03.mkv` (main ep 3) for media 42 -> corresponding files {0,1,3}, main {0,3}, `main_by_episode(3)`=file 3, `main_by_episode(99)`=none, unselected indices for selection {0,3} = `[1,2]`. Validation errors verbatim: `torrent is nil`, `no file indices provided`, `provider extension not found` (Seiton: `provider not found`), `smart select is not supported for movies or single-episode series`, `no episode numbers provided`, `failed to select files, can't tell seasons apart` (3 duplicated episode numbers), `failed to select files, could not find the right season files`.

### 22.7 Format engine (`format.rs`) - ported from `atf.cpp` semantics

Fields: `title=Show A`, `episode=4`, `total=`(empty), `group=SubsPlease`. Rows: `%title% - $num(%episode%,2)` -> `Show A - 04`; `$if(%total%,/%total%)` -> ``; with total 12 -> `/12`; `$if(%group%,by %group%,no group)` -> `by SubsPlease`; value with special chars `a,b(c)` inserted via `%x%` inside `$if2(%x%,def)` -> `a,b(c)`; `$upper(abc)` -> `ABC`; `$pad(7,3,0)` -> `007`; `$pad(7,4,ab)` -> `aba7`; `$replace(a-b-c,-,_)` -> `a_b_c`; `$substr(abcdef,1,3)` -> `bcd`; `$cut(abcdef,3)` -> `abc`; `$len(abc)` -> `3`; `$triml(xxab,x)` -> `ab`; `$and(a,b)` -> `true`, `$and(a,)` -> ``; `$or(,)` -> ``; `$not()` -> `true`; `$equal(4,04)` -> `true`; `$equal(a,A)` -> `true`; `$greater(10,9)` -> `true`; `$ifequal(1,1,yes,no)` -> `yes`; `line1\nline2` -> newline; `  a   b  ` -> `a b`; unknown `%zzz%` stays; lone `%`; nested `$if($equal(1,1),$upper(x))` -> `X`. Filter-value integration: `%watched%` empty when 0 (row 10 above).

### 22.8 Properties and robustness

`proptest`: `evaluate` never panics on arbitrary Unicode element/value; `parse_size` monotone in numeric prefix for fixed unit; `format_size(parse_size(x))` stable within 0.1 unit; sort by state priority is stable; `run_filters` never changes an item from discarded to not discarded; re-examine idempotent; XML/JSON/share-string round-trips; RSS parser fuzz (`cargo fuzz` target `rss_parse`) must not panic or exceed 10 MiB memory on a 10 MiB input.

### 22.9 UI acceptance checklist (manual or gpui-test driven)

1. Torrents page shows cached feed offline instantly; chip text correct. 2. Group headers/counts; collapse state persists. 3. Column sort first-click directions (episode/size/S/L/D/date descending, others ascending) and toggling. 4. Checkbox semantics: check -> Selected, uncheck -> DiscardedNormal, Shift-range within group, status text `Marked N torrents.`. 5. Enter/double-click downloads the row even when unchecked. 6. Context menu enable rules (unidentified anime disables Info and Quick filters; empty info link disables View torrent information). 7. Quick filter "Discard all torrents for this anime" creates the filter for the CLICKED row's anime (D-17). 8. Discard marked archives titles, list refreshes, restart keeps them discarded. 9. Search box Enter runs feed search, chip appears, closing restores latest. 10. Filter wizard: 3 pages, preset selection, Back/Next/Finish states, empty-condition error dialog text, Discard-type combo hidden for Select, condition editor value controls per element, operator lists per element, `100` -> `100 MiB` normalization, scope page label text. 11. Settings pages: defaults, enable/disable dependencies (auto-check -> interval/radios; anime folder -> fallback -> folder combo/subfolder; open -> app radios -> path), Filters toolbar enable rules, Reset confirmation, Import/Export texts. 12. Auto-downloader: rule form validation messages, simulation modal, queue actions, profile form. 13. Notifications text format. 14. Dark/light/frosted/opaque renders; no horizontal overflow at 900 px window width. 15. Idle CPU with page hidden and no timers due is ~0.

### 22.10 Performance budgets

`examine` of 300 items x 10 filters (identification cached) < 20 ms; first paint of cached Torrents page < 50 ms; feed parse of 300 items < 15 ms; weak-prefer bucketed sibling scan O(n) average; memory of a 2000-item snapshot < 8 MiB.

---

## 23. Traceability table (source feature -> spec section)

### 23.1 Taiga `T1` (path prefix `taiga/src/v1/`)

| Source (file: function/feature) | Spec |
|---|---|
| `base/rss.cpp`: `ParseChannel`, `ParseItem`, `ParseDocument` (item validity, entity decode, namespace elements) | 5.3 |
| `track/feed.h/.cpp`: `FeedItemState`, `Discard(option)`, `IsDiscarded` | 3.1, 8.2 |
| `track/feed.cpp`: `operator<` (state priority `{1,2,3,4,0}`) | 7.2 step 11, 9.2 |
| `track/feed.cpp`: `operator==` (guid/link/title) | 5.7, 8.7 |
| `track/feed.cpp`: `TorrentCategory`, `GetTorrentCategory`, `TranslateTorrentCategory` | 3.1, 7.4, 8.3 |
| `track/feed.cpp`: `Feed::GetDataPath`, `Load()`, `Load(data)`, `TidyFeedItemDescription` | 6.4, 5.3, 5.5 |
| `track/feed.h`: `seeders/leechers/downloads/file_size/info_link/magnet_link/new_episode` | 3.1, 5.4, 7.5 |
| `track/feed_source.cpp`: `GetFeedSource` | 5.2 |
| `track/feed_source.cpp`: `ParseFeedItemFromSource` for AniDex, AnimeTosho, NyaaSi, SubsPlease, TokyoToshokan | 5.4 |
| `track/feed_source.cpp`: Acgnx, Minglong, NyaaPantsu branches | 24 (excluded) |
| `track/feed_aggregator.cpp`: `HandleFeedError`, DDoS, 4xx/5xx | 6.2 |
| `track/feed_aggregator.cpp`: `CheckFeed` (headers, status text, progress) | 6.1, 6.2 |
| `track/feed_aggregator.cpp`: `ExamineData` (parse, identify, last-aired, categorize, mark, filters x2, archive, sort) | 7 |
| `track/feed_aggregator.cpp`: `ExamineData` AnimeBytes regex hack | 24 (excluded) |
| `track/feed_aggregator.cpp`: `Download` (queue build, sort by anime id/episode/date, FIFO) | 14.1 |
| `track/feed_aggregator.cpp`: `FindFeedItemByLink` | 5.7 (`ItemKey`) |
| `track/feed_aggregator.cpp`: `HandleFeedCheck` (save, examine, success, notify/download) | 6.5, 17, 18.1 |
| `track/feed_aggregator.cpp`: `HandleFeedDownload`, `HandleFeedDownloadError` | 14.5, 14.7 |
| `track/feed_aggregator.cpp`: `GetTorrentApplicationPath`, `GetTorrentDownloadPath`, `HandleFeedDownloadOpen` (per-client CLI args) | 14.3, 15.3 |
| `track/feed_aggregator.cpp`: `IsMagnetLink`, `ValidateFeedDownload` | 14.2, 14.4 |
| `track/feed_aggregator.cpp`: `TorrentArchive` (Load/Save/Contains/Size/Add/Clear) | 16, 4.1 |
| `track/feed_filter.h`: enums (elements, operators, match, action, option), condition, filter, preset | 3.3, 8.1-8.4 |
| `track/feed_filter.cpp`: `ApplyFilterOperator`, `EvaluateCondition` | 8.5 |
| `track/feed_filter.cpp`: `ApplyFilter`, debug description | 8.6, 8.9 |
| `track/feed_filter.cpp`: `ApplyPreferenceFilter` | 8.7 |
| `track/feed_filter_manager.cpp`: `InitializePresets`, `AddPresets`, `GetPresets` | 8.10 |
| `track/feed_filter_manager.cpp`: `Filter`, `FilterArchived`, `MarkNewEpisodes` | 7.2, 7.5, 7.7, 8.6 |
| `track/feed_filter_manager.cpp`: `Import`, `Export` | 8.8 |
| `track/feed_filter_manager.cpp`: `GetFansubFilter`, `SetFansubFilter`, `AddDiscardFilter` | 8.10, 9.5, 11.7 |
| `track/feed_filter_util.cpp`: `TranslateElement/Operator/Value/Matching/Action/Option/Condition(s)`, shortcodes, `CreateNameFromConditions` | 8.3, 8.4, 8.8, 8.9, 8.10 |
| `track/recognition_validate.cpp`: `IsBatchRelease`, `IsValidAnimeType`, `IsValidFileExtension`, `ValidateOptions`, `ValidateEpisodeNumber` | 7.3, 7.4 |
| `track/episode_util.cpp`: `GetEpisodeHigh/Low/Range`, `IsEpisodeRange`, `GetVolumeRange`, `GetVideoResolutionHeight`, `NormalizeVideoResolution` | 5.6, 7.1, 9.3 |
| `media/anime_item.cpp`: `IsEpisodeAvailable`; `media/anime.h` enums, `kSeriesStatuses/Types/kMyStatuses` | 3.2, 8.3, 10.4 |
| `base/file.cpp`: `ParseSizeString`, `ToSizeString`, `ValidateFileName` | 5.6, 14.3.1 |
| `base/string.cpp`: `InStr`, `StartsWith`, `EndsWith`, `IsEqual`, `CompareStrings`, `LimitText`, `Url::Encode` | 8.5, 9.3, 6.3 |
| `base/crypto.cpp`: `StringCoder` (share string) | 8.8 |
| `base/atf.cpp`, `taiga/script.cpp`: format engine and variables | 20 |
| `taiga/http.cpp`: `IsDdosProtectionEnabled`, error strings, progress text | 6.2 |
| `taiga/settings_keys.cpp`: all `rss/torrent/*` keys and defaults | 4.2, 11 |
| `taiga/settings.cpp`: filter XML load/save, `AddPresets` on empty | 8.8, 8.10 |
| `taiga/timer.cpp`: `timer_torrents` | 17 |
| `taiga/stats.cpp`: torrent file count/size | 11.6 |
| `ui/dlg/dlg_torrent.cpp`: columns, groups, toolbar, commands 100-103, context menu, sort, check/shift/keys, custom draw, `RefreshList`, `Search`, `SetTimer`, `EnableInput` | 9.1-9.6 |
| `ui/dlg/dlg_feed_filter.cpp`: wizard pages 0-2, messages, page 1 toolbar and combos, page 2 anime list | 10.1-10.5 |
| `ui/dlg/dlg_feed_condition.cpp`: element/operator/value controls | 10.4, 8.4 |
| `ui/dlg/dlg_settings*.cpp`, `dlg_settings_page.cpp`, `resource.rc` (Discovery, Downloads, Filters pages; presets combos; import/export/reset dialogs; browse dialogs) | 11.1-11.3, 8.8 |
| `ui/dlg/dlg_settings_advanced.cpp` (archive limit, torrent file path, magnet) | 11.5 |
| `ui/dlg/dlg_settings.cpp`: `AddTorrentFilterToList`, `RefreshCache` | 11.3, 11.6 |
| `ui/ui.cpp`: `OnFeedCheck`, `OnFeedDownloadSuccess/Error`, `OnFeedNotify` | 6.5, 9.6, 18.1 |
| `ui/command.cpp`: `SearchTorrents`, `TorrentAddFilter` | 9.6, 10 |
| `ui/menu.cpp`: `UpdateTorrentsList`; `docs/recon/menu.xml` `TorrentListRightClick`, `QuickFilters`, anime-list Search submenu entries | 9.5, 9.6 |
| `ui/dlg/dlg_main.cpp`: search bar mode Feed (cue, Enter), sidebar item, `Torrent` tray tip navigation | 9, 9.6, 18.1 |
| `ui/dlg/dlg_anime_list.cpp`: drag to sidebar Torrents | 24 (NAV-13 excluded) |
| `ui/dlg/dlg_anime_info_page.cpp`: fansub preference link, "use alternative" | 8.10, 11.7, 6.3 |
| Qt tree: `gui/main/navigation_widget.cpp` Torrents stub, `gui/media/media_menu.cpp` `torrents()`, `gui/settings/settings_dialog.cpp` Torrents node, `gui/media/media_dialog.ui` torrent-search field | 9, 11, 11.7 |

### 23.2 Seanime `SEA` (path prefix `seanime/internal/`)

| Source (file: function/feature) | Spec |
|---|---|
| `library/anime/autodownloader_types.go`: rule, profile, condition, comparison/episode/action enums | 3.4, 4.1 |
| `library/autodownloader/autodownloader.go`: `New`, `SetSettings`, `Start`, `Run`, `start` loop (interval >= 15 else 20), `RunCheck`, simulation results | 13.2, 13.3, 13.10, 17 |
| `...autodownloader.go`: `CleanUpDownloadedItems` (`library/autoscanner:343`) | 4.1, 13.12 |
| `...autodownloader.go`: `checkForNewEpisodes` (offline skip, hooks, no rules) | 13.3, 13.11 |
| `...autodownloader.go`: `fetchRunData`, provider selection, existing hashes | 13.4 |
| `...autodownloader.go`: `groupTorrentCandidates`, `getRuleProfiles`, `getRuleListEntry` | 13.5 |
| `...autodownloader.go`: `isTorrentAlreadyDownloaded`, `isEpisodeAlreadyHandled` | 13.5, 13.6.6 |
| `...autodownloader.go`: `calculateCandidateScore`, `selectBestCandidate` | 13.7 |
| `...autodownloader.go`: `getDelaySettings`, `handleDelayedItem`, `handleNewEpisode`, `processEpisodeCandidate`, `selectAndDownloadBestCandidates`, `downloadDelayedItems`, `queueTorrentForDelay`, `downloadTorrent` | 13.8, 14 |
| `...autodownloader.go`: `retryQueuedDebridItems`, debrid branches | 14.7 (generalized), 24 |
| `...autodownloader.go`: `notifyDownloadResults` | 18.2 |
| `...autodownloader.go`: `torrentFollowsRule`, `inherit*FromProfiles`, `isProviderMatch` | 13.6 |
| `...autodownloader.go`: `isAdditionalTermsMatch`, `isReleaseGroupMatch`, `isTitleMatch` (contains/likely, `ComparisonThreshold` 0.8), `isSeasonAndEpisodeMatch` | 13.6.1-13.6.6 |
| `library/autodownloader/autodownloader_helpers.go`: `isExcludedTermsMatch`, `isConstraintsMatch`, `isProfileValidChecks`, `calculateTorrentScore`, `isResolutionMatch`, `getReleaseGroupToResolutionsMap` | 13.6, 13.7, 13.4 |
| `library/autodownloader/autodownloader_torrent.go`: `NormalizedTorrent`, `mergeNormalizedTorrents`, `fetchTorrentsFromProviders` (latest + group/resolution searches, limiter 2 rps), `GetMagnet` | 13.4, 12.2 |
| `library/autodownloader/helpers.go`: `GetReleaseGroupToResolutionsMap` (legacy) | superseded by 13.4 |
| `library/autodownloader/hook_events.go`, hook triggers | 24 (excluded) |
| `library/autodownloader/{autodownloader,comparison}_test.go`, `test.go` | 22.4 |
| `database/models`: `AutoDownloaderRule/Profile/Item/Settings`; `db_bridge/autodownloader_*` | 4.1, 4.2 |
| `handlers/auto_downloader.go`: run, simulation, rule CRUD + validation, delete `-1` (finished), profiles CRUD, items list/delete | 13.9, 13.10 |
| `handlers/settings.go`: auto-downloader settings save/defaults | 4.2, 13.2 |
| `handlers/torrent_client.go`: `HandleTorrentClientDownload` (smart select, deselect, add to list), `AddMagnetFromRule`, `GetFiles`, `Action`, list | 14.6, 14.8, 13.9, 15.4 |
| `torrents/torrent/search.go`: `searchAnime`, providers, previews, caching/TTL, `isProbablySameEpisode` | 12.3, 12.5 |
| `torrents/torrent/repository.go`, `magnet.go` (`ResolveMagnetLink`), `utils.go` (`StrDataToMagnetLink`) | 12.2, 14.2, 5.6 |
| `torrents/autoselect/search.go`: `shouldSearchBatch`, `validateBatchResults`, resolution/batch fallback loop, provider limit | 12.5 |
| `torrents/autoselect/{autoselect,comparison,file_selection}.go`: profile scoring, cached-torrent boost, streaming selection | 24 (excluded: streaming/debrid) |
| `torrents/analyzer/analyzer.go` | 14.8 |
| `torrents/availability/monitor.go` | 12.7 |
| `torrent_clients/qbittorrent/{client,start}.go` + sub-clients (`torrent`, `application`) | 15.1 |
| `torrent_clients/transmission/*` | 15.2 |
| `torrent_clients/torrent_client/repository.go` (start/exists/list/active count/add/remove/pause/resume/deselect/get files) | 15, 15.4 |
| `torrent_clients/torrent_client/torrent.go` (status normalization) | 15.1, 15.2 |
| `torrent_clients/torrent_client/smart_select.go` | 14.8 |
| `torrent_clients/builtin_client/*` | 24 (excluded) |
| `extension/hibike/torrent/types.go` (provider interface, smart-search options, `AnimeTorrent`) | 12.2 |
| `goja/goja_bindings/scanner_utils.go` query helpers; `util/strings.go:CleanMediaTitle` | 12.4 |
| `util/parsing.go` (`StringToBytes`, `NormalizeResolution`, `ExtractResolutionInt`), `util/comparison/{filtering,matching}.go` | 5.6, 13.6 |
| `library/anime/entry_download_info.go` | 12.5 |
| `api/anilist/media_helper.go` (`GetCurrentEpisodeCount`, `GetAllTitles`, `IsMovieOrSingleEpisode`) | 13.6.6, 12.3 |
| `api/metadata/types.go:GetOffset` | 13.6.6, 12.5 |
| `SEAWEB/auto-downloader/*` (page, rule form, batch form, profiles, queue, shared fields) | 13.9 |
| `SEAWEB/entry/_containers/torrent-search/*` (drawer, table, badges, download modal, selection) | 9.7, 12.6, 14.6 |
| `SEAWEB/_features/anime-library/_containers/anime-auto-downloader-button.tsx` | 13.9 |
| `SEAWEB/torrent-list/*`, `qbittorrent/page.tsx` | 15.4 (list) / 24 (embedded WebUI page) |
| Torrent client settings (`models.TorrentSettings`: host/port/user/pass/path/tags/category, `ShowActiveTorrentCount`) and getting-started defaults | 11.4, 4.2, 15 |

### 23.3 Recon/FEATURES cross-reference

TOR-01 -> 5, 6; TOR-02 -> 7; TOR-03 -> 8; TOR-04 -> 8.10, 10; TOR-05 -> 9; TOR-06 -> 6.5, 11.1, 17, 18; TOR-07 -> 14, 16; TOR-08 -> 15; TOR-09 -> 6.3, 12; TOR-10 -> 8.10, 11.7; TOR-11 -> 5.1, 24; TOR-12 -> 24 (partially reversed for rules); TOR-13 -> 24; TOR-14 -> 13; TOR-15 -> 20; SET-TOR-01/02/03 -> 11.1/11.2/11.3; SET-ADV-02 -> 11.5; MEDIA-13 -> 6.3, 11.7; DATA-07 -> 11.6; SHELL-04 -> 18.

---

## 24. Intentionally excluded items (and why)

| Excluded | Source | Reason |
|---|---|---|
| nyaa.net, Pantsu (`nyaa.pantsu`, `nyaa.pt`), minglong, ShanaProject, acgnx feeds and their extractors/presets | `T1:feed_source.cpp`, `dlg_settings_page.cpp:325-336` | Defunct or unreachable (TOR-11); product decision. |
| AnimeBytes title pre-processing regex and source | `T1:feed_aggregator.cpp` | AnimeBytes is a private tracker needing auth; hack existed only for Anitomy. |
| Anitomy-based parsing/recognition (`Meow.Parse/Identify`, trigram/Jaro-Winkler scoring, `SearchEpisodeRedirection`, `anime-relations.txt`) | `T1:track/recognition*.cpp` | Replaced by the habari + matcher + hydrator + mapping port (product decision, MATCH-20). |
| Windows registry lookup of the default `.torrent` application (`GetDefaultAppPath`) and the hard-coded `C:\Program Files\qBittorrent\qbittorrent.exe` default | `T1:taiga/settings_keys.cpp`, `base/file.cpp` | Windows-only, unreliable; replaced by OS handler (`open`) plus explicit custom path (TOR-13). |
| Win32 ListView/rebar/toolbar/TaskDialog/balloon implementation details | `T1:ui/*` | Replaced by GPUI components with the same behaviour (sections 9-11). |
| Taiga debug-mode row colouring and description rewriting | `T1:feed_filter.cpp`, `dlg_torrent.cpp` | Replaced by non-destructive trace (8.9). |
| Drag an anime from the list onto the sidebar Torrents item / search box | `T1:dlg_anime_list.cpp` | NAV-13 skipped; context menu and buttons cover it. |
| Discord/HTTP/mIRC/Twitter announce on download or update; Torrent-related sharing | `T1` sharing modules | Product decision (SHARE-*). |
| MAL/Kitsu anime ids and service-specific `%id%`/`%animeurl%` | `T1:script.cpp` | AniList only. |
| Taiga per-service databases and XML files (`feed.xml` per host, `history.xml`) | `T1:taiga/path.cpp` | Replaced by SQLite snapshots/archive (DATA-08). |
| Seanime provider-extension runtime (goja JS), extension repository/marketplace, extension settings UI | `SEA:extension*`, `extension_repo` | Heavy, plugin surface; replaced by five native providers behind one trait (TOR-12). |
| Hook manager and every `OnAutoDownloader*`/`OnTorrentSearch*` event | `SEA:hook`, `autodownloader/hook_events.go` | Plugin API not offered. |
| Debrid services (Real-Debrid/TorBox), `UseDebrid`, instant-availability badges, debrid retry | `SEA:debrid/*`, `autodownloader.go` | Product decision (only local clients); the queue-retry idea is generalized (14.7). |
| Seanime built-in BitTorrent client (anacrolix): ports, connection limits, queue/force-start, sequential, rename, move storage, trackers, recheck | `SEA:torrent_clients/builtin_client` | Needs an embedded engine; product decision limits clients to OS handler, qBittorrent, Transmission. |
| Torrent streaming/mediastream, stream file selection, auto-play of selected torrent | `SEA:torrentstream`, `SEAWEB` streaming modals | Streaming is out of scope (Decision 2). |
| Auto-select best release for streaming (profiles `AutoSelectProfile`, resolution/group/codec/source/language scoring, cached-torrent boost, multi-audio bonuses) | `SEA:torrents/autoselect/{autoselect,comparison,file_selection}.go` | Duplicates Taiga prefer filters and auto-downloader profiles; only its search-side helpers (`should_search_batch`, `validate_batch_results`, resolution fallback) are kept (12.5). |
| Adult "special" providers, `IncludeSpecialProviders`, sukebei | `SEA:torrents/torrent/search.go`, provider types | Out of scope; `is_adult` media simply disables smart search in the drawer (Seanime does the same). |
| `GetTorrentInfoHash` page scraping | provider interface | Hashes come from feeds/magnets/`.torrent`; no scraping. |
| Embedded qBittorrent Web UI iframe page and torrent-list route | `SEAWEB/qbittorrent/page.tsx` | Replaced by the optional Transfers panel (15.4). |
| Deprecated `EnableEnhancedQueries`, `HideTorrentList` | `SEA:models.go` | Deprecated upstream. |
| Seanime WebSocket events for UI sync | `SEA:events` | In-process channels instead (2.2). |

---

## 25. Deviations from sources and open uncertainties

### 25.1 Deviations (each is intentional; tests cover both behaviours where relevant)

D-1 AniList CANCELLED maps to FinishedAiring. D-2 default discovery source is Nyaa (Taiga: TokyoTosho for latest, Nyaa for search). D-3 no default custom client path. D-4 strict season check default on. D-5 "Complete" batch heuristic. D-6 source detection falls back to request host. D-7 Nyaa info hash/magnet built from `nyaa:infoHash`. D-8 generic sources get size/magnet/info link extraction. D-9 `<br>` handled in description tidy. D-10 size parser accepts `B/K/M/G/T`. D-11 `extract_resolution_int` bug fixed. D-12 conditional GET. D-13 search title uses romaji, not the display-language title. D-14 notification dedupe by item key. D-15 archive also matches by info hash. D-16 duplicate discard filters suppressed. D-17 "Discard all torrents for this anime" uses the clicked row's anime. D-18 ASCII case folding kept for parity. D-19 invalid shortcodes rejected. D-20 missing `enabled` attribute = enabled. D-21 Taiga anime ids on import are dropped/flagged. D-22 file export alongside the u16-limited share string. D-23 `filters_initialized` flag prevents re-seeding defaults after the user clears the list. D-24 button label "Discard marked". D-25 auto-check never replaces a visible search list. D-26 startup feed check when overdue. D-27 condition editor preserves ids not in the pick list. D-28 rules reject episodes < 1 after absolute offset. D-29 offline search cache use. D-30 hashes derived from magnets so hash-less providers work in rules. D-31 empty alternatives in term lists ignored. D-32 delay skip requires `skip_delay_score > 0`. D-33 bencode validation of `.torrent` downloads. D-34 delayed items are woken at their due time. D-35 stable download sort. D-36 the download queue continues after failures. D-37 anime folder assignment after successful download. D-38 explicit "Add to my list" instead of silent add. D-39 queued rule items retried against the client. D-40 client removal after failed selection does not delete data unless downloaded. D-41 qBittorrent login tolerance for bypass/`Ok.`. D-42 `autoTMM=false` sent with `savepath`. D-43 the drawer's Batch switch starts off when more than one episode is already downloaded (the gaps are then single episodes, issue #103). D-44 filter elements Seeders and Source (unknown seeders never match). D-45 automatic downloads (8.11) replace `new_action == download`: they run after manual checks too, never fetch episodes at or below progress, in the library or already downloading, and can wait for a better release. D-46 every examined item records the decision that set its state (8.9). D-47 group searches widen the latest feed (8.11.3). D-48 the UI says "Skip" where Taiga says "Discard" (menu, marked bar, filter editor, Archive); stored values keep `discard`. D-49 the Torrents header shows clock times (feed from, last and next check) instead of Taiga's `[MM:SS]` countdown, so the page does not redraw every second.

### 25.2 Uncertainties to resolve during implementation

U-1 **Feed URLs and liveness** could not be verified (sandbox egress blocked). Preset URLs come from Taiga's source (`dlg_settings_page.cpp`) and reputation; AnimeTosho `feed.animetosho.org/rss2?only_tor=1` and Nyaa `page=rss` are believed current; TokyoTosho category ids and search parameters (`terms=`, `searchName=`) and AniDex's current domain must be re-checked with `cargo xtask check-feeds` before release. Checked live on 2026-10-14 (#5): see the live check note in 5.1 (AnimeTosho moved to `animetosho.org/feed/rss2` and is frozen, AniDex is down, the rest work). U-2 **Sorensen-Dice edge semantics** of `adrg/strutil` (multiset vs set bigrams, strings shorter than 2 runes) must be confirmed against that library's source or by generating golden values; the 0.8 threshold makes ordinary cases robust. U-3 **Smart query syntax** (Nyaa/AnimeTosho operators `| ( ) " -`) follows their documented Elasticsearch-style search but was not tested live; Seanime's extension code was unavailable. Fall back to plain space-joined tokens if a source rejects operators. U-4 **Transmission 4.1 JSON-RPC 2.0** vs the classic API (15.2). U-5 **Seanime default `download_automatically`**: settings.go seeds `true` while the UI form defaults to false; Seiton uses true. U-6 **`is_adult` handling**: Seanime disables smart search for adult media; whether Seiton exposes adult content at all is governed by SYNC-12.

---

## Appendix A. Synthetic feed fixtures (for `feed_parse.rs`)

The fixtures are synthetic (modelled on the extractor code because live feeds were unreachable during research); replace/augment with captured live samples when `check-feeds` is run. Hash used everywhere: `0123456789abcdef0123456789abcdef01234567`.

**A.1 Nyaa** (`channel link https://nyaa.si/`):
```xml
<rss xmlns:atom="http://www.w3.org/2005/Atom" xmlns:nyaa="https://nyaa.si/xmlns/nyaa" version="2.0"><channel>
<title>Nyaa - Home - Torrent File RSS</title><description>RSS Feed for Home</description><link>https://nyaa.si/</link>
<item><title>[Erai-raws] Sousou no Frieren - 12 [1080p][Multiple Subtitle][ABC123]</title>
<link>https://nyaa.si/download/1234567.torrent</link><guid isPermaLink="true">https://nyaa.si/view/1234567</guid>
<pubDate>Fri, 29 Mar 2024 16:35:00 -0000</pubDate>
<nyaa:seeders>152</nyaa:seeders><nyaa:leechers>3</nyaa:leechers><nyaa:downloads>941</nyaa:downloads>
<nyaa:infoHash>0123456789abcdef0123456789abcdef01234567</nyaa:infoHash><nyaa:categoryId>1_2</nyaa:categoryId>
<nyaa:category>Anime - English-translated</nyaa:category><nyaa:size>1.2 GiB</nyaa:size><nyaa:comments>0</nyaa:comments>
<nyaa:trusted>Yes</nyaa:trusted><nyaa:remake>No</nyaa:remake>
<description>&lt;a href="https://nyaa.si/view/1234567"&gt;#1234567 | [Erai-raws] Sousou no Frieren - 12 [1080p]&lt;/a&gt; | 1.2 GiB | Anime - English-translated | 0123456789abcdef0123456789abcdef01234567</description>
</item></channel></rss>
```
Expected: kind NyaaSi; `info_link = https://nyaa.si/view/1234567`; `link = https://nyaa.si/download/1234567.torrent`; size 1288490188; seeders 152 / leechers 3 / downloads 941; `info_hash` as above; `magnet` built with `dn` and trackers; `feed_category = Anime - English-translated`; `pub_date = 2024-03-29T16:35:00Z`; description `#1234567 | [Erai-raws] Sousou no Frieren - 12 [1080p] | 1.2 GiB | Anime - English-translated | 0123...567`.

**A.2 AnimeTosho** (`channel link https://animetosho.org/`):
```xml
<item><title>[SubsPlease] Sousou no Frieren - 12 (1080p) [ABCD1234].mkv</title>
<link>https://animetosho.org/view/subsplease-sousou-no-frieren-12-1080p-abcd1234.n1234567</link>
<pubDate>Fri, 29 Mar 2024 16:32:11 +0000</pubDate>
<description><![CDATA[<strong>Total Size</strong>: 1.30 GB<br/><strong>Download Links</strong>: <a href="https://animetosho.org/storage/torrent/ab/x.torrent">Torrent</a> | <a href="magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&amp;dn=x">Magnet</a>]]></description>
<enclosure url="https://animetosho.org/storage/torrent/ab/x.torrent" type="application/x-bittorrent" length="12345"/>
<guid isPermaLink="true">https://animetosho.org/view/subsplease-sousou-no-frieren-12-1080p-abcd1234.n1234567</guid></item>
```
Expected: `link = enclosure url`; `info_link = guid`; size 1300000000; `magnet = magnet:?xt=urn:btih:0123...&dn=x` (second entity decode turns `&amp;` into `&`); hash from magnet.

**A.3 SubsPlease** (`channel link https://subsplease.org/`, `xmlns:subsplease="https://subsplease.org/rss"`): item with `<link>magnet:?xt=urn:btih:0123...&amp;dn=...</link><guid isPermaLink="false">0123...</guid><category>1080p</category><subsplease:size>1.4 GiB</subsplease:size>`, pubDate `Fri, 29 Mar 2024 16:30:00 +0000`. Expected: size 1503238553; `magnet = link`; hash; `feed_category = 1080p`; `guid.is_permalink=false`; `info_link` none. Torrent-link variant (`?t`, the preset): `<link>https://nyaa.si/view/1234568/torrent</link>`, guid = base32 info hash (`isPermaLink="false"`). Expected: hash = decoded guid, magnet built from it (#5, checked live; see `fixtures/live/subsplease.xml`).

**A.4 TokyoTosho** (`channel link https://www.tokyotosho.info/`): 
```xml
<item><title>[Judas] Sousou no Frieren (Season 1) [1080p][HEVC x265 10bit][Multi-Subs] (Batch)</title>
<link>https://www.tokyotosho.info/download/xyz.torrent</link><guid isPermaLink="true">https://www.tokyotosho.info/details.php?id=1234567</guid>
<pubDate>Sat, 30 Mar 2024 10:00:00 +0000</pubDate>
<description><![CDATA[<a href="magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567">Magnet Link</a><br />Size: 12.5GB<br />Comment: Batch of season 1]]></description></item>
```
Expected: size 12500000000; magnet extracted (prefix `magnet:?`); description `Batch of season 1`; `info_link = guid`; category Batch via parser (`(Batch)`).

**A.5 AniDex** (`channel link https://anidex.info/`): item `<title>[Judas] Sousou no Frieren (Season 1) [1080p] Batch</title><link>https://anidex.info/dl/123456</link><guid isPermaLink="true">https://anidex.info/torrent/123456</guid><description>Category: Anime - Sub | Size: 12.5 GiB | Language: English | Batch | Uploader: x</description>`. Expected: size 13421772800; `hint_category = Batch` (description contains ` Batch `); `info_link = guid` (D-7 family).

**A.6 Generic** (`channel link https://example.org/`): `<item><title>[Grp] Show - 01 [720p]</title><link>https://example.org/t/1.torrent</link><enclosure url="https://example.org/t/1.torrent" length="734003200" type="application/x-bittorrent"/></item>` -> size 734003200; no seeders; category by parse.

## Appendix B. Shortcode quick reference

Action: `discard`, `select`, `prefer`. Match: `all`, `any`. Option: `default`, `deactivate`, `hide`. Operator: `equals`, `notequals`, `gt`, `ge`, `lt`, `le`, `beginswith`, `endswith`, `contains`, `notcontains`. Element: `meta_id`, `meta_status`, `meta_type`, `meta_episodes`, `meta_date_start`, `meta_date_end`, `user_tags`, `user_status`, `local_episode_available`, `episode_title`, `episode_number`, `episode_version`, `episode_group`, `episode_video_resolution`, `episode_video_type`, `file_title`, `file_category`, `file_description`, `file_link`, `file_size`.

## Appendix C. Default filters as Taiga XML (import fixture)

```xml
<item action="select" match="any" option="default" enabled="true" name="Select currently watching"><condition element="user_status" operator="equals" value="1"/></item>
<item action="select" match="all" option="default" enabled="true" name="Select airing anime in plan to watch"><condition element="meta_status" operator="equals" value="2"/><condition element="user_status" operator="equals" value="5"/></item>
<item action="discard" match="all" option="default" enabled="true" name="Discard dropped"><condition element="user_status" operator="equals" value="4"/></item>
<item action="discard" match="any" option="deactivate" enabled="true" name="Discard and deactivate not-in-list anime"><condition element="user_status" operator="equals" value="0"/></item>
<item action="discard" match="any" option="default" enabled="true" name="Discard watched and available episodes"><condition element="episode_number" operator="le" value="%watched%"/><condition element="local_episode_available" operator="equals" value="True"/></item>
<item action="prefer" match="any" option="default" enabled="true" name="Prefer high-resolution files"><condition element="episode_video_resolution" operator="equals" value="1080p"/></item>
```
