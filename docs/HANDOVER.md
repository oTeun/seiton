# Handover — Seiton rewrite (session 1 → session 2)

> **Work tracking moved to GitHub (2026-10-03).** Open work lives in
> [issues](https://github.com/oTeun/seiton/issues), the workflow (GitHub flow, PR test
> installers, automatic releases from `main`) is in `CONTRIBUTING.md`. The "Next steps" and
> "Known open issues" sections below are history; their open items were migrated to issues.

Read this first, then `docs/ARCHITECTURE.md`, `docs/PLAN.md` and `docs/FEATURES.md`.

## What Seiton is

A Rust + GPUI rewrite of the anime tracker Taiga. The owner's brief:
- Taiga's features and behaviour, AniList as the only service (no MAL or Kitsu).
- Zeron's frontend design: frosted dark glass, Geist fonts, Solar icons.
- Seanime's matching algorithms: the habari parser, the matcher and hydrator, and episode mapping.
- Lightweight, and **everything must work offline**.

Branch: `claude/loving-pascal-ot3aez`. Draft PR: [oTeun/seiton#1](https://github.com/oTeun/seiton/pull/1) (base `main`). The old Python prototype has been deleted.

## Owner decisions (binding; recorded in FEATURES.md → "Decisions")

- **Platforms:** MVP targets **Windows**. Keep everything cross-platform: OS-specific code lives only in `seiton-platform` or behind `cfg`. The Linux window is opaque, which is accepted. macOS comes later.
- **Player detection:** **mpv only**, through JSON IPC (a named pipe on Windows, a Unix socket elsewhere).
  - Seiton launches mpv with `--input-ipc-server`.
  - For mpv started elsewhere, Seiton offers to add the setting to `mpv.conf`.
  - No other players, and no streaming or browser detection.
- **Update triggers:** **percent watched** (default 80 %) is CORE, alongside Taiga's delay and on-close triggers. The countdown pauses while mpv is paused.
- **Offline-first:** caching plus Taiga's offline update queue are central. Every page renders from SQLite, queued edits survive restarts, and sync resumes when the connection comes back.
- **CORE pages:** home dashboard, and a **separate airing schedule page**.
- **Episode mapping** (absolute → season-relative numbers) is CORE and part of matching.
  - Provider: **AniZip** (`https://api.ani.zip/v1/episodes?anilist_id=`), with a configurable base URL, cached offline.
  - Do NOT use Seanime's private Animap server. Taiga's `anime-relations.txt` is dropped as outdated.
- **Torrents and Seanime's auto-downloader:** the complete spec is `docs/specs/TORRENTS.md`. The owner reviewed §25 on 2026-09-30:
  - build **everything** in the spec (feed page + filters, auto-downloader with rules/profiles, OS handler, qBittorrent, Transmission);
  - default feed **Nyaa** (D-2); auto-downloader `download_automatically` defaults to **true** (U-5), the auto-downloader itself defaults off;
  - all deviations D-1..D-42 are **accepted as written**.
- **Scope after the MVP (2026-09-30):** the owner wants every CORE *and* LATER feature built, not just the MVP ("keep going, implement everything"). SKIP stays skipped.
- **Dropped:** Discord Rich Presence, HTTP announce, mIRC, Twitter, and every MAL/Kitsu feature.
- **Tray:** the tray icon, minimize-to-tray and close-to-tray are CORE.
- **AniList client ID:** the owner registers it. Login uses a loopback redirect, with token paste as a fallback. Never hardcode a client ID.

## State at handover

All of the following are committed. On Linux, fmt, clippy with `-D warnings`, and all 166 tests pass.

| Crate | Status | Notes |
|---|---|---|
| `seiton-core` | done | model, enums, seasons, scores, `entry_with_episode_watched` and other edit rules, `DirtyFields`/`EntryPatch`, formatting; deviations from Taiga are listed in the crate docs |
| `seiton-parse` | done | habari v0.1.12 port; all 218 golden cases pass; `parse(&str) -> Metadata` |
| `seiton-store` | done | SQLite (WAL, migrations in `src/sql/`), `apply_edit` (edit + history + queue merge in one transaction), queue API with in-flight reconciliation, `replace_list_from_server`, cache TTLs, `Settings`/`Session` JSON, `DataDirs` (a `portable` file next to the exe turns on portable mode) |
| `seiton-anilist` | done | reqwest client, rate limiter (30/min default, 429 backoff), typed errors including `Offline`, all queries and mutations, `LoopbackServer` auth, `parse_pasted_token` |
| `seiton-mapping` | done | `MappingProvider` trait and `AniZipProvider`; keeps the raw JSON so the store can cache it verbatim |
| `seiton-ui` | M0 done | Zeron Dark theme global, motion, Geist, 36 Solar icons, component recipes, frost and edge-fade elements |
| `seiton` (app) | M3 done (session 2) | `services.rs` starts store/AniList/sync/images (token from the keyring, `--data-dir`, `--debug`, daily log); `AppState` renders from the store and pumps `SyncEvent`s. Pages in `app/src/pages/`: Anime List (virtualized table + cards, sort, filter from the titlebar search box, inline progress/score, context menu, column show/hide), details dialog (edit status/progress/score/dates/rewatch, display title/synonyms/folder/notes), Search (filters, cached/local offline), History (queue + log, clear), Home dashboard, Schedule (week in local time, list or all airing), Settings (account login/paste/public list, sync, app, library folders, recognition, mpv, cache, proxy), first-run welcome; keyboard shortcuts in `actions.rs`; NAV-06 status strip in `status.rs` |
| `seiton-platform` | done (session 2) | `secrets` (OS credential store), `tray` (tray-icon on Windows/macOS, badge + tooltip; Linux no-op), `instance` (single instance over a named pipe/Unix socket), `shell` (notify-rust notifications, open folder), `window` (native hide/show for close/minimize-to-tray) |
| `seiton-player` | done (session 2) | pure `NowPlayingSession` + `decide` (Taiga rules + percent trigger + pause + ahead policy + ask-first), mpv JSON IPC client with reconnect polling (`mpv::watch`), launcher, `mpv.conf` helper; `tests/mpv_live.rs` drives a real mpv (`-- --ignored`) |
| `seiton-library` | done (session 2) | `discover`, `prepare`/`LibraryIndex::hydrate` (two phases so the app can prefetch `missing_data`), `StoreEpisodeData`, `next_episode_number` |
| `seiton-matching` | done (session 2) | Seanime matcher/hydrator port: normalization, `MediaContainer` token index, scoring `Matcher` (user synonyms first, deterministic ties), `Hydrator` over the `EpisodeData` trait (AniZip mappings + prequel/sequel trees from `walk_media_tree`), `MediaTreeAnalysis`, `find_discrepancy`, `identify` for now playing. Seanime's matcher/hydrator/tree tables pass against live-data fixtures (`tests/fixtures`, regenerate with `fetch.py`); deviations listed in the crate docs |
| `seiton-sync` | done (session 2) | `SyncService`: account (`restore_session`/`login`/`logout`, viewer cached in store kv), background `run()` loop (sleeps until next queue due / probe / command), queue drain (settle, oldest first, 5 min retry, global hold on 429/5xx, pause on expired token), push-before-pull list sync (public list by username without an account), connectivity tracker with 15 s -> 5 min probe backoff, stale metadata + 404 invalidation, schedule cache, search with cached/local offline fallback, AniZip mapping cache (misses remembered), `ImageCache` (conditional revalidation, cooldown, offline hits only). Events over `async_channel`. Network behind `AniListApi`/`MappingProvider`/`ImageTransport`, time behind `Clock`; tests use a scripted fake with tokio's paused clock |
| `seiton-torrent` | core done (session 3) | `TorrentService` (feeds Nyaa/AnimeTosho/SubsPlease/Tokyo Tosho/generic RSS, examine via the matcher, Taiga filter engine + XML/JSON/share-string import/export, archive, search + smart search, Seanime-style auto-downloader with rules/profiles/simulation, download pipeline, qBittorrent/Transmission/OS handler, scheduling, offline). Own tables via `src/sql/001_torrents.sql` with `torrent.schema_version` in kv; settings in kv `torrent.settings`. Not built: availability monitor (§12.7), transfers polling (§15.4), Transmission JSON-RPC 2.0, bucketed weak-prefer scan, cancelling a running check, released-episode hint (§7.6); never run against live feeds/clients |
| `seiton-import` | done (session 3) | Taiga settings/list import (roxmltree), plan + apply |

## Known open issues

1. **UI seen on Windows (session 2).** The debug build renders the M0 shell correctly, frosted titlebar/sidebar included. On Windows a window capture works (launch, `GetWindowRect` + `CopyFromScreen`).
2. **CI is green on Linux and Windows** (run 36726483922). The zui fork builds and the workspace tests pass on `windows-latest`. A cold Windows build takes about 24 min.
3. **The zui gpui fork needs Rust ≥ 1.95.** Workspace `rust-version = "1.95"`; the toolchain file is `stable`. In a fresh container, run `rustup update stable`.
4. **Linux build deps:** `libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev libx11-xcb-dev libxcb-xkb-dev libfontconfig-dev`. For running headless you also need `mesa-vulkan-drivers` (lavapipe), `xvfb`, and `XDG_RUNTIME_DIR` set.
5. **Remaining M0 TODOs:**
   - persist window geometry (`app/src/main.rs`);
   - Linux caption-button layout ignores GNOME's `button-layout`;
   - hover washes use plain gpui hover instead of Zeron's fades;
   - Solar has no magnet or download icon, so pick replacements for the torrents UI.
6. **Behaviour choices that need owner review:**
   - `seiton-core`: see its report; for example, POINT_10 display truncates, and Cancelled/Hiatus are trusted.
   - `seiton-anilist`: cleared dates are sent as nulls, and manga relation edges are dropped.

## Reference sources (not in the repo; re-clone into the scratchpad)

```
git clone --depth 1 https://github.com/erengy/taiga        # src/v1 = full legacy app, src/gui = Qt rewrite
git clone --depth 1 https://github.com/zeronsh/zeron       # MIT; design reference only
git clone --depth 1 https://github.com/5rahim/seanime      # matching: internal/library/{scanner,anime}, internal/util/comparison
git clone https://github.com/5rahim/habari && git -C habari checkout v0.1.12
```

Taiga's `res/menu.xml` is missing from the shallow clone; a copy is in `docs/recon/menu.xml`. The recon docs in `docs/recon/` quote the constants and algorithms with source paths. Use them before re-reading the source.

## Next steps (docs/PLAN.md)

1. ~~`seiton-matching`~~ done. Integration notes for `seiton-library`: build the container from `candidate_ids(collection)` (collection first), fetch relation nodes and tree nodes that are missing (`MediaTreeWalk::missing`, `needs_episode_data`), and back `EpisodeData` with the store's `mapping` cache (convert `seiton_mapping::AnimeMapping` to `EpisodeMapping`).
2. ~~`seiton-sync`~~ done. Wiring notes for M3: build one `seiton_anilist::Client` (and share its `HttpConfig::build_client()` for AniZip and `HttpImages`), spawn `SyncService::run` on the gpui_tokio runtime, pump the event receiver into `AppState`, call `queue_changed` after every `Store::apply_edit`, `refresh_schedule(false)` when the Schedule/Home page opens, `refresh_anime` for the details dialog. The token itself lives in the keyring (`seiton-platform`).
3. ~~M3 pages~~ done. Known gaps, left for M5 polish: column resize/reorder (LIST-02), search "load more" pagination (SRCH-01), per-page remembered search text (NAV-05), multiple modeless details dialogs and persisted dialog geometry (MEDIA-12), window geometry (SHELL-02), posters are cached at full size (downscale in the image cache for the RSS budget), dates use UTC "today" (use the local date).
   - Dev tools: `cargo run -p seiton-sync --example seed -- <dir>` fills a data dir from AniList search; `cargo run -p seiton -- --data-dir <dir>` runs on it; `--example live_check` runs every read query against AniList (caught the invalid `userPreferred(stylised:)` argument).
4. ~~M4~~ done: `app/src/playing.rs` (mpv events -> identify -> session -> list edits; library index, play next, open folder, manual match), `nowbar.rs` (NP-01/05), `desktop.rs` (tray, close/minimize-to-tray, start minimized, single-instance show). Verified end to end with a real mpv and a generated episode file: Ctrl+N launched mpv, the bar counted down and the entry moved to Completed. Gaps: notifications use notify-rust's default Windows app id (shows as PowerShell) and clicking them does nothing yet; library index is in memory only (persistent index/folder watching are LATER).
5. **M5 (session 3, in progress):**
   - Done: window geometry (SHELL-02, fits small screens), local-date "today" and DST-safe schedule days, posters decoded as display-size thumbnails in a 24 MB LRU (at least 100) loaded lazily newest-first, startup work overlapped with gpui's platform init, per-data-dir single instance, About section + generated crate notices (`scripts/crate_notices.py`), notifications as "Seiton" with click-to-show and an unrecognized-media notice, library folder manager on the Library page, CI `release.yml` (portable zip artifact, 30 MB check).
   - Budget, measured with `seed --bulk 1000` (`%TEMP%\seiton-refulk`): release exe 16 MB; first frame 376-396 ms from `main` (about 310 ms is gpui's D3D/DirectWrite init and native window creation; `--debug` logs `startup:` stages); working set ~75 MB idle, levels off ~105 MB after scrolling all 501 cards.
   - Remaining: offline soak, keyboard accessibility pass, FEATURES.md re-audit, a UI polish pass over every page (owner: "the UI has some bugs / ugly parts").
6. **Parallel feature work (session 3), merged 2026-10-01:** seasons + statistics; list power features (columns, filter syntax, multi-select, batch edit, export, external links); search paging + per-page search text + nav shortcuts; appearance (light theme, accents, surfaces, font family/size via `ui_size`, reduced motion), command palette (Ctrl+K) and remappable shortcuts (`keymap.rs`); persistent library index (`002_library_index.sql`), folder watching (`notify`), library browser with rename/trash, matching rules, play menu + candidate picker, library progress segments on list rows; shell extras (autostart, update check, Now Playing page, notifications with action ids via `system.rs`, adult content, history limit, Taiga import); details in their own windows (MEDIA-12); torrent core.
   - Merge notes: text sizes are `.text_size(ui_size(layout::TEXT_*))`, never `px()`. The startup library scan setting is `library.scan_at_startup` (the duplicate `startup.scan_library` was removed). `Matcher::score_all(lf, exclude)` backs both `candidates` and `match_file_excluding`.
   - Merged 2026-10-03: torrent UI + wiring (`app/src/torrents.rs`, `pages/torrents*.rs`, `settings_torrents.rs`, `autodl.rs`, `torrent_find.rs`; client passwords in the keyring), NAV-04 titlebar main menu + About + F1 help, now-playing marks on rows/cards, NP-12 candidates on the Now Playing page, HIST-02 row remove, SET-ACC-01 sign-up link, UI polish pass (loading rows, card caption heights, details window follows font settings), UI-22 macOS menus, SHELL-13 i18n infrastructure (`seiton_ui::i18n::{tr, trf}`, user catalogs in `<data dir>/locales/`, Settings > Language; owner wants English only, so no catalogs ship and most page strings are not converted).
   - Torrent UI gaps: feed table has no column resize/show-hide or Description/Filename columns; filter edits apply immediately (no OK/Cancel working copy); no "multiple series" rule form or title preview; no "Select files..." download view; drawer has no cross-provider search; downloads are a tab, not a popover; torrent notifications ignore the app's notification settings. None of the torrent UI has been checked visually or against live feeds/clients.
   - CI's clippy is newer than local (Rust 1.99 flags `result_large_err`; box large error payloads).

## Working method that worked

- **One Sonnet subagent per crate or page**, running in the background.
  - The prompt names the exact FEATURES IDs, the recon sections and the reference paths.
  - The agent may only edit its own crate and must not touch the root `Cargo.toml` or other crates.
  - Each agent gets its own `CARGO_TARGET_DIR` in the scratchpad, to avoid lock contention.
  - The agent must pass `cargo test`, `clippy --all-targets -D warnings` and `fmt --check` for its crate, and must **not commit**.
- **The lead reviews and commits.** After each agent finishes, the lead re-runs its tests, skims the key files, commits only that crate's paths, and pushes. The lead owns the root `Cargo.toml`, `Cargo.lock` and the docs.
- **Pure crates stay free of gpui and IO.** That keeps them testable headlessly; follow the dependency direction in ARCHITECTURE.md.
- **Commit trailers** used on this branch:
  ```
  Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
  Claude-Session: <session url>
  ```
