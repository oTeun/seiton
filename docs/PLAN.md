# Seiton build plan

> **Historical.** This is the plan Seiton was first built from, kept for context and not updated.
> M0 to M5 and most of the "Later" list are done; CI and the working method have changed since.
> For the current state see [FEATURES.md](FEATURES.md) (status per feature),
> [ARCHITECTURE.md](ARCHITECTURE.md) and [CONTRIBUTING.md](../CONTRIBUTING.md) (workflow, checks).

Each milestone lists the FEATURES.md IDs it closes. A milestone is done when its crates build
on Linux and Windows CI, `cargo clippy -D warnings` and `cargo test` pass, and the listed
features work. Pure crates are built test-first against ported Seanime/habari fixtures.

## M0 — Skeleton and design system
Workspace + all crate stubs, pinned gpui fork, CI (Linux: fmt, clippy, test; Windows: build +
test), release profile (LTO, strip, panic=abort). `seiton-ui`: theme tokens, fonts, icons,
motion, component recipes. App window: titlebar + caption buttons, sidebar with nav entries,
inset frosted card, empty pages, status strip.
Closes: SHELL-01/02/05/24, UI-01..15, NAV-01/03/04 (shell parts).

## M1 — Pure core (parallel with M0)
`seiton-core` model/formatting/seasons; `seiton-parse` habari port with 218 golden tests;
`seiton-matching` normalization, variations, container, matcher, hydrator, media-tree analysis,
discrepancies, with Seanime's test tables.
Closes: DATA-02/03, SEAS-01, UI-14 (logic), MATCH-01..10, 13, 14, 19.

## M2 — Store, AniList, mapping, sync
SQLite schema/migrations and repositories; settings/session JSON; keyring. AniList client,
loopback OAuth, rate limiter, all queries; AniZip provider; sync engine with offline queue,
connectivity, TTL policy; image cache.
Closes: DATA-01/04/05/07/09/10/11, SYNC-01..10, MATCH-23.

## M3 — Core pages
Anime List (table + cards, sorting, filtering, inline edits, context menu), anime details
dialog, Search (+ offline), History/queue, Home dashboard, Schedule page, Settings (accounts,
app, library, recognition, mpv, cache, proxy), first-run flow.
Closes: LIST-01..10, MEDIA-01..04/09..12, SRCH-01..03/06, HIST-01/02, NAV-02/05..07/10/16,
AIR-*, NP-11, SET-*-CORE, SHELL-03.

## M4 — Library, mpv, now playing, tray
Folder discovery + local file index, play next, mpv IPC + launcher + mpv.conf helper,
now-playing session and bar, percent trigger, manual match, tray + minimize/close to tray,
notifications, single instance.
Closes: LIBR-01..04/09, DET-01/05/06/13/17..19, NP-01..09/14, MATCH-11/12, SHELL-04/07/08.

## M5 — Hardening and Windows release
Performance budget checks, crash-free offline soak, accessibility pass on keyboard nav,
About + third-party notices, Windows installer/portable zip in CI artifacts.
Closes: remaining CORE items; FEATURES.md re-audited so every CORE item is checked off.

## Later (ordered by owner priority)
1. Torrents + auto-downloader per `docs/specs/TORRENTS.md` (TOR-*, SET-TOR-*).
2. Library index/folder watching, play random/last, library page (LIBR-05..08/10, MATCH-16/18).
3. Seasons page, statistics, batch edit, advanced filter syntax, export.
4. Light theme/accents/command palette/keybinding editor, macOS backend.

## Working method
Sonnet subagents implement one crate or page at a time from the spec sections and the upstream sources,
test-first for pure crates. The lead reviews each diff, runs the full check suite, and commits.
Crates in different directories are built in parallel; the workspace manifest and CI are owned
by the lead.
