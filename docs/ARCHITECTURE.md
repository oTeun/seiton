# Seiton architecture

Seiton is a lightweight, offline-first anime tracker: Taiga's feature set, AniList as the only
service, Zeron's frosted-dark GPUI frontend, and Seanime's title/episode matching.

Companion docs: `docs/FEATURES.md` (feature index, IDs referenced below), `docs/PLAN.md`
(the original milestones, historical), and `docs/specs/*` (subsystem specs).

## Principles

1. **Offline-first.** SQLite is the source of truth. Every page renders from local data. Network
   work (AniList, AniZip, images, schedule) only refreshes caches or drains the update queue.
   A missing connection is a normal state, not an error.
2. **Lightweight.** Idle CPU ~0 (no polling timers in the UI; the only periodic work is the mpv
   pipe probe and queue retry). Targets: cold start < 400 ms to first paint, < 120 MB RSS with a
   1000-entry list, release binary < 30 MB (35 on Linux). Virtualized lists everywhere; posters decoded at
   display size.
3. **Pure core, thin shell.** Parsing, matching, episode mapping, the now-playing state machine,
   sync merging and torrent filters are pure Rust with no IO and no gpui, so they are unit-tested
   headlessly. IO lives in service crates; gpui only in `seiton-ui` and the app binary.
4. **Windows first, portable always.** OS-specific code (named pipes, tray, notifications,
   autostart, keyring, single instance) lives only in `seiton-platform` behind traits, with
   Windows and Linux implementations from day one (CI checks both). macOS comes later: until
   then its build is experimental and unsigned, and the release workflow only makes it on
   request.
5. **One way to do things.** No plugin runtimes, no multi-service abstraction, no theme library.

## Workspace

```
crates/
  core/       seiton-core      model: Anime, ListEntry, enums, FuzzyDate, Season, formatting (DATA-02/03, UI-14, SEAS-01)
  parse/      seiton-parse     habari port: filename -> ParsedName (MATCH-01/02)
  matching/   seiton-matching  normalization, title variations, MediaContainer, matcher, hydrator,
                               media-tree analysis, discrepancies (MATCH-03..19)
  store/      seiton-store     SQLite schema + migrations, repositories, caches, update queue,
                               history, settings/session JSON (DATA-*, SYNC-03 storage)
  anilist/    seiton-anilist   GraphQL client, queries, auth (loopback), rate limiter (SYNC-01/02/05/07/08)
  mapping/    seiton-mapping   MappingProvider trait + AniZip impl (MATCH-23)
  sync/       seiton-sync      sync engine: queue drain, pull/merge, staleness, connectivity (SYNC-03/04/06/09, DATA-09/10)
  library/    seiton-library   folder discovery, local-file index, play next/random (LIBR-*)
  player/     seiton-player    mpv IPC client + launcher, now-playing session state machine (DET-*, NP-*)
  platform/   seiton-platform  tray, notifications, single instance, keyring, autostart, open path,
                               network-change hint (SHELL-*, DATA-09)
  torrent/    seiton-torrent   feeds, filters, automatic downloads, torrent clients (docs/specs/TORRENTS.md)
  ui/         seiton-ui        theme tokens, motion, fonts/icons, component recipes (UI-*)
app/          seiton           binary: AppState, pages, dialogs, wiring of services to UI
```

Dependency direction (as in the `Cargo.toml` files): `parse`, `mapping` and `platform` depend on
no other Seiton crate; every other crate uses `core`. On top of that, `matching` uses `parse`;
`sync` uses `store` + `anilist` + `mapping`; `library` uses `matching` + `mapping` + `store`;
`torrent` uses `library` + `matching` + `parse` + `mapping` + `store`; `ui` uses only gpui
besides `core` (the model types it formats), never the store or a service; `app` depends on
everything. No crate below `app` depends on gpui.

## Key technology choices

| Concern | Choice | Why |
|---|---|---|
| UI | `gpui` from `zeronsh/zui` rev `18a89af` (+ `gpui_platform`, `gpui_tokio`), `gpui-base` from `zeronsh/gpui-component` rev `103f13d` for text input + scrollbars | Only way to get Zeron's BackdropBlur/EdgeFade frosted glass; same versions Zeron ships |
| Async | tokio via `gpui_tokio` | Zeron's pattern; reqwest needs tokio |
| HTTP | reqwest (rustls, json, gzip, socks) | proxy support (SET-ADV-01) |
| DB | rusqlite (bundled), WAL, one writer thread | offline source of truth; no ORM |
| Config | serde_json files in the per-OS data dir (`directories`) | settings.json, session.json |
| Secrets | `keyring` crate | AniList token never on disk in plain text |
| Logging | `tracing` + `tracing-appender` daily file | SHELL-05 |
| Tray | `tray-icon` + `muda` (Windows/macOS), `zbus` StatusNotifierItem + DBusMenu (Linux) | Pure Rust; Linux checks live watcher/host presence (`IsStatusNotifierHostRegistered`) and restores hidden windows if the host disappears. X11 hides via `x11rb` unmap/withdraw; Wayland closes and reopens the window |
| Notifications | `notify-rust` (Linux/macOS), `winrt-notification`/`tauri-winrt-notification` (Windows) | SHELL-04 |
| Strings | own Sorensen-Dice (`seiton-matching`) and Levenshtein (`seiton-torrent`) | parity with Seanime |
| Images | gpui image loading from our disk cache; `image` for downscaling thumbnails | DATA-04 |

## Runtime model

- **AppState** (`Entity<AppState>` in `app`) holds UI-facing snapshots: list entries by status,
  current page + nav history, now-playing view model, sync/connectivity status, toasts/status bar.
  Pages render from memory only, because a hover redraws the whole page: data from the store
  (queue, history, airing schedule, off-list anime) is read into `AppState` or `PageState` when
  a page opens or an event says it changed, never in a render function (#125). Off-list anime go
  through `Shell::want_anime`, which reads missing ones off the UI thread. The torrent pages'
  anime views (`AppState::torrent_lookup`) are a snapshot of the whole cache: one background
  reader in `app/src/torrent_service.rs` reads them again when the list, titles or library folders
  change, and the pages draw with the old ones until then. Clicks that need more than a few
  rows (the "Why?" trace, quick filters, saving Torrent preferences) go through
  `AppState::torrent_job`, which runs them in order off the UI thread (#254).
  `AppState` notifies for small things too (a toast, navigation, the playback clock), so what
  is built from it is kept until its own inputs change, never dropped on every notify (#246): the collection
  pages' filtered and sorted items are keyed by `AppState::list_version` (list rows,
  per-anime settings, library index) and the settings they read, other cached data by
  `data_version`, recognition data by `Store::metadata_version`.
- **Page entities** (#126): a page with its own timers or polls is an `Entity` that the `Shell`
  draws with `.cached(...)`, so its redraws (countdown, transfers poll, hover) re-render only
  that page. It holds its UI state and talks back through `PageEvent`s that the `Shell`
  subscribes to (open settings, search, open details); helpers shared with `Shell` code are
  generic over the view (`select_box` via `SelectHost`, `segmented`, `text_field`). A page is an
  entity (`TorrentsPage`, `SettingsView`, `AnimePage`, `HomePage`, ...; the Anime List and
  Browse share `CollectionPage`) unless `Shell::render_page` still draws it itself (#299).
  A cached page redraws only when it is
  notified, so it must `cx.observe` every entity it reads, and narrow events stand in for a full
  `AppState` notify where only one page draws the data (`PosterLoaded`, `EpisodeImagesChanged`).
  Pages with one scrolling column share the `Shell`'s scroll handle so Back and Forward restore
  the position. New pages should follow the same pattern; the `Shell` keeps routing, overlays and
  the Esc chain. The sidebar body is a cached `ChromeSlot` that redraws only when the `Shell`
  notifies. gpui always renders the root view, and the titlebar stays uncached: a reused
  subtree does not carry its window-control hitboxes (drag strip, caption buttons).
- **No IO or whole-list work in render** (#125, #258). Pages draw what is in memory and ask for the
  rest off the UI thread. On the Library page the folder listings and the "is this folder
  connected" checks (`AppState::check_library_folders`) run on blocking threads and late answers
  are dropped by a token; counts and sort orders are kept per library index. Lists that scroll by
  themselves use gpui's `list`; rows inside a page that scrolls as a whole use
  `seiton_ui::windowed`.
- **Services** run on tokio and own IO: `SyncService` (list sync, metadata, schedule and mapping
  caches) and `TorrentService` (feeds, automatic downloads, clients). They talk to the UI through
  `async_channel` event streams that the app pumps into `AppState` with `cx.spawn`, and receive
  commands through handles. Services never hold gpui types. The other service crates have no
  service object: `AppState` drives the mpv connection (`app/src/playing.rs`) and the library
  scans (`app/src/library_ops.rs`), and images go through `ImageCache` in `seiton-sync`.
- **Store** is accessed through a single `Store` handle (connection pool of 1 writer + N readers,
  WAL). Every user edit goes: UI action -> `Store::apply_edit` (updates entry, appends history,
  merges into queue) -> event -> UI refresh, then `SyncService` drains the queue when online.
  An edit, and `EntryChanged` after its push, re-reads only its own rows (`AppState::reload_rows`
  patches them in, #247); the queue and history are re-read once, on the `QueueChanged` event
  that follows. `AppState::reload_list` reads everything, for a pull (`ListReplaced`) and for
  changes that touch every row.

## Offline and caching (DATA-09/10/11, SYNC-03)

- Tables: `anime` (metadata JSON + typed columns used for sort/filter, `fetched_at`),
  `list_entry`, `anime_user` (display title, synonyms, folder), `update_queue` (anime id, dirty
  field mask, merged values, attempts, last_error), `history`, `search_cache` (query key ->
  ids, `fetched_at`), `airing` (schedule rows), `mapping` (AniZip JSON by AniList id),
  `image_meta` (url, etag/last-modified, path, size), `local_file` (path, parsed data, media id,
  episode, locked/ignored). The torrent tables (`torrent_*`, `autodl_*`, `auto_waiting`) keep
  their SQL in `seiton-torrent` (`crates/torrent/src/sql/`) and run through `seiton-store`'s
  shared migration runner under the `torrent` scope in `schema_version` (also keeping the legacy
  `kv` key `torrent.schema_version` in step so older builds do not re-run migrations).
- Queue semantics follow Taiga: per-anime dirty-field bitmask, edits merged, 10 s settle before
  sending, oldest first, 5 min retry after failure, pushed before any list pull, an in-flight
  request never overwrites newer local edits. The queue survives restarts and is only cleared
  by an explicit user action. Exception (#55): a change AniList rejects for good (validation
  error, deleted media) is marked stuck, is not retried automatically and does not hold back
  the pull; the next pull restores AniList's version and drops it ("Retry now" sends it once
  more). Exception (#243): the store remembers which account its list and queue belong to
  (`anilist.list_owner`, kept across logout). A login checks whose token it is before the
  token is used for anything else. For another account it asks before dropping the queued
  edits, forgets the entry ids and pulls the new list before it pushes; the same happens
  (without the question) after a public list was read.
- Connectivity: a `Connectivity` state (Online / Offline / Degraded) fed by request outcomes;
  while offline, services back off and a cheap probe (HEAD to graphql.anilist.co) runs with
  exponential backoff (15 s -> 5 min). On recovery the queue drains, then stale caches refresh.
  The OS network-change hint (`seiton_platform::network`: Windows connectivity hint,
  NetworkManager over D-Bus on Linux, nothing elsewhere) runs that probe at once when the network
  comes back or goes away. It stays a hint: the probe's answer decides the state.
- TTLs (stale-while-revalidate, never evict to satisfy offline use): metadata 1 h airing /
  7 d finished; list pull on startup + manual; schedule 1 h; search 1 d; mapping 7 d;
  images revalidated with If-Modified-Since after 7 d.

## Matching pipeline (Seanime port)

`path -> seiton_parse::parse (habari) -> LocalFile{parsed, folder titles} -> Matcher over
MediaContainer(user list + one-hop relations) -> media id -> Hydrator(episode, type) ->
MediaTreeAnalysis + MappingProvider for absolute numbering -> (media id, relative episode)`.
Constants, thresholds and tie-breaks follow Seanime's scanner exactly; the 218
habari golden cases and Seanime's table tests are ported as Rust tests. User synonyms and manual
matches (MATCH-11) take priority: a file matched by hand is a locked `local_file` row, which scans
keep. Now Playing takes what the library stored for a file (`LibraryIndex::known`) and only matches the
others itself. A changed list (`MatchMedia::fingerprint_all`) matches every unlocked file again. A scan
never overwrites a file action made while it ran (`Store::local_files_apply`).

## Player (mpv only)

`seiton-player` connects to mpv's JSON IPC (`\\.\pipe\seiton-mpv` on Windows, a socket in the
runtime dir on Unix; name configurable), `observe_property` on `path`, `media-title`,
`time-pos`, `duration`, `pause`, `eof-reached`. Seiton launches mpv itself with
`--input-ipc-server` when playing; for mpv started elsewhere the user adds the line to
`mpv.conf` (Seiton offers to do it). The `NowPlayingSession` state machine (NP-02) is pure and
driven by player events + a clock, with triggers: percent watched (the main one, default
85 %), an optional delay (off by default), on close, countdown paused while mpv is paused.

## UI

`seiton-ui` re-implements Zeron's design system (Zeron's `crates/ui` is app-coupled and cannot be
reused wholesale): Theme global with Zeron Dark tokens, motion presets, popover/dialog/menu
recipes, Geist fonts and Solar icons embedded with `include_bytes!`/`rust-embed`. Shell: 38 px
custom titlebar, animated sidebar, inset rounded content card over frosted glass (opaque on
Linux). Pages: Home, Anime List (per status; table + cards), Schedule, Browse, History, Library,
Settings, the per-anime page (banner, information, list entry, episodes; part of the
back/forward history) and the now-playing bar.

## Licensing

Seiton is GPL-3.0 (compatible with Taiga, Seanime and habari, all GPL-3.0, from which logic is
ported). Zeron (MIT) design values, Geist (OFL-1.1), Solar icons (CC BY 4.0, attribution
required) and gpui (Apache-2.0) are credited in `THIRD_PARTY_NOTICES.md` and the About dialog.
