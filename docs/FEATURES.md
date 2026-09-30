# Seiton master feature index

Seiton = Rust + GPUI, cross-platform (Linux/macOS/Windows) reimplementation of Taiga. AniList only. Zeron look (frosted dark glass, Geist, Solar icons, sidebar + inset card). Seanime matching (habari port, scanner matcher, hydrator). Everything else follows Taiga.

Legend: `[CORE]` MVP, `[LATER]` keep after MVP, `[SKIP]` drop. `v1` = legacy Win32 Taiga (full feature set), `Qt` = Taiga Qt rewrite, `SEA` = Seanime, `ZER` = Zeron. `-> repl:` marks the cross-platform replacement of a Windows mechanism. Reasons (LATER/SKIP) are terse by design.

Sources: taiga_gui.md (A=Qt, B=v1), taiga_core.md, seanime_matching.md, zeron_design.md, menu.xml.

---

## SHELL: application shell, window, platform integration

- SHELL-01 [CORE] Single instance: second launch focuses the running window (Qt: shared memory + local socket) -> repl: interprocess/single-instance crate.
- SHELL-02 [CORE] Main window: default size, minimum size, geometry + maximized state persisted, centered first run (v1 960x640, Qt 1024x700, ZER 1320x880 min 900x600).
- SHELL-03 [CORE] First-run flow: no account -> "Welcome, set up your account now?" opens Settings > Accounts (v1).
- SHELL-04 [CORE] Native OS notifications (replace v1 balloons/Qt tray balloon): confirm-update, unrecognized media, update failed, new torrents; click focuses window/page.
- SHELL-05 [CORE] File logging to daily log in data dir; warn threshold, debug with `--debug`.
- SHELL-06 [LATER] CLI flags `--debug`, `--verbose` (v1 also `allowmultipleinstances`) — diagnostics only, not MVP.
- SHELL-07 [LATER] Tray icon: Open / Settings / Exit menu, click restores window, green/red recognized badge (Qt), tooltip "Watching: title #ep" (v1) -> repl: tray-icon crate; Linux SNI varies.
- SHELL-08 [LATER] Close-to-tray, minimize-to-tray, start minimized — depends on tray.
- SHELL-09 [LATER] Autostart at login (v1 registry) -> repl: XDG autostart / LaunchAgent / Run key — polish.
- SHELL-10 [LATER] Window title shows playing anime "#ep (out of range)" (v1) — polish.
- SHELL-11 [LATER] About dialog: version, links, author, contributors, third-party licenses (Seiton-specific credits + required OFL/CC BY/Apache notices).
- SHELL-12 [LATER] Update check via GitHub releases API (v1 `update.php`) — not needed for MVP.
- SHELL-13 [LATER] Localization (Qt `.ts`, v1 translate tables); English-only at MVP.
- SHELL-14 [LATER] Import existing Taiga data (v1 `settings.xml`/`history.xml`/`anime.xml`, Qt JSON `compat`) — onboarding nicety.
- SHELL-15 [SKIP] Windows Mica backdrop + dark titlebar, window snapping (`win::Snappable`) — ZER custom titlebar/glass replaces.
- SHELL-16 [SKIP] Self-updater running NSIS installer, Update/Software Update dialogs (IDD_UPDATE*) — Windows-only mechanism; per-OS packaging instead.
- SHELL-17 [SKIP] `update.php` call that sends username/service to taiga.moe — privacy leak.
- SHELL-18 [SKIP] Easter egg "Orange" (Beep melody, title change), Twitter "Tigers harmed" stat.
- SHELL-19 [SKIP] Debug build Debug button/menu, dropped-file parse test, `debug:` filter.
- SHELL-20 [SKIP] Qt-only plumbing: translator, QSS, Qt style factory, non-left double-click swallowing, single-instance shared memory.
- SHELL-21 [SKIP] Windows taskbar progress/list, `WM_TASKBARCREATED`, TaskDialog/Rebar/SysLink/RichEdit controls — Win32 widget toolkit.
- SHELL-22 [SKIP] Taiga-specific Donate and Support links (taiga.moe) — replace with Seiton links in About.
- SHELL-23 [SKIP] v1 housekeeping timers (60 s list redraw, 10 min image-cache free, 10 s stats) — reactive GPUI state replaces.

## UI: Zeron design system and visual shell

- UI-01 [CORE] Shell layout: unified custom titlebar, resizable animated sidebar, main content as inset rounded card over glass (ZER shell, PANEL_RADIUS 10).
- UI-02 [CORE] Frosted-glass surfaces via zeronsh/zui gpui fork (BackdropBlur, EdgeFade); Linux window opaque (GLASS_ALPHA 1.0), macOS/Windows 0.80.
- UI-03 [CORE] Zeron Dark token set (oklch neutrals, indigo accent, danger/warning/success, ink/hairline/wash helpers, layout constants).
- UI-04 [CORE] Typography: bundled Geist + Geist Mono (16 TTF, OFL), rem-based sizes, fallback fonts per OS.
- UI-05 [CORE] Solar icon set (CC BY 4.0, tinted SVG), replaces Taiga Material Symbols; only icons Seiton needs.
- UI-06 [CORE] Motion: cubic-bezier evaluator, presets (hover fade 150 ms, menu, dialog, collapse, tab slide), animated sidebar width.
- UI-07 [CORE] Component recipes as free fns over Theme: buttons (ghost/primary/danger), inputs, toggle switch, select/dropdown, menu rows, popover card, modal + scrim, tooltip, tabs, badges.
- UI-08 [CORE] Thin auto-fading scrollbars, edge-fade scroll bands, virtualized lists (`list()`/ListState) for big lists.
- UI-09 [CORE] Loaders: spinner, poster-loading spinner, skeleton rows/bars.
- UI-10 [CORE] Inline notice chips (error/warning) and status strip (ZER 24 px) hosting sync/playback messages.
- UI-11 [CORE] Client-side window controls: Linux self-drawn caption buttons, Windows 36 px caption buttons, macOS traffic lights.
- UI-12 [CORE] Confirmation dialogs (remove entries, clear history/queue, delete file, cancel update, start rewatch) in ZER dialog style; input dialogs (episode, notes).
- UI-13 [CORE] Poster image element: 2:3 cover crop, rounded mask, spinner while loading, progress overlay (Qt cards).
- UI-14 [CORE] Formatting rules: list status names, airing status, type, "Winter 2024", durations "Nm", relative times, episode ranges, HTML synopsis stripping.
- UI-15 [CORE] Third-party notices: Geist OFL, Solar CC BY attribution, Apache (gpui), MIT (Symbols) — licence compliance.
- UI-16 [LATER] Light theme + follow OS appearance (Appearance::from_window) — brief is dark-first.
- UI-17 [LATER] Accent presets (Zeron indigo, Orange, Amber, Green, Cyan, Blue, Pink) and Frosted/Opaque preference — theming polish.
- UI-18 [LATER] User font choice (System UI or installed family) and UI base size (12-20) — polish.
- UI-19 [LATER] Reduced-motion option (System/On/Off), pause animations when backgrounded — accessibility polish.
- UI-20 [LATER] Command palette (Ctrl/Cmd-K): jump to anime/page/action — ZER feature; not in Taiga.
- UI-21 [LATER] User-remappable keybindings (gpui `actions!`, shortcuts settings page) — defaults ship at MVP.
- UI-22 [LATER] macOS native app menus (`cx.set_menus`) — v1 menubar replacement on mac only.
- UI-23 [SKIP] Multi-theme library (30 built-ins) and VS Code theme importer — bloat.
- UI-24 [SKIP] Zeron syntax palette, terminal/markdown/diff/browser panes, sounds, file icons — app-domain specific.
- UI-25 [SKIP] Qt QSS light/dark themes, Material Symbols, v1 `data/theme/`, UI theme setting — ZER theme replaces.
- UI-26 [SKIP] Redundant v1 chrome: menubar toolbar band plus main toolbar, rebar, hand-drawn sidebar separators, F10/Alt menu hot-tracking.

## NAV: navigation, toolbar, search box, status bar, shortcuts

- NAV-01 [CORE] Sidebar: Search; Anime List with 5 status children and live counts (Watching, Completed, Paused, Dropped, Planning); History with pending-queue badge; Library; separators; sidebar toggle.
- NAV-02 [CORE] Startup page: Anime List > Watching if non-empty, else Anime List; pages lazily constructed on first visit.
- NAV-03 [CORE] Back/Forward history (Alt+Left/Right, mouse buttons XBUTTON1/2); duplicates moved to end; switching clears selection message.
- NAV-04 [CORE] Titlebar/toolbar actions: main menu button (toggle detection/sharing/sync, Help, Exit), Synchronize (Ctrl+S, disables window while syncing), Settings; ZER titlebar cluster hosts them.
- NAV-05 [CORE] Global search box: context placeholder ("Filter list or search AniList" etc.), per-page remembered text, clear button, Ctrl+F / F3 focus, Esc clears, Enter runs remote search.
- NAV-06 [CORE] Status bar messages by priority (Sync, Export, Playback, Selection) + spinner: "Logged in as", "Synchronizing... (45%)", "Authenticating...", "Updating list entry...", queued-for-update, "Anime removed from database", export result, "Could not find episode #N", selection summary "N items · N episodes · avg".
- NAV-07 [CORE] Core global shortcuts: Ctrl+S sync, Ctrl+N play next, Ctrl+R play random, F5 refresh per page (list=scan episodes, history, search, seasons, torrents, info), F1 help/support.
- NAV-08 [LATER] Alt+1..9 opens library folder N; Ctrl+Tab / Ctrl+Shift+Tab cycles status tabs — power-user shortcuts.
- NAV-09 [LATER] Toolbar "Library folders" and "External links" dropdowns (whole-button menus) — duplicate of menus/settings.
- NAV-10 [LATER] Home page (Qt stub "TODO") — realised as dashboard, see NP-11.
- NAV-11 [LATER] Profile page/toolbar button (Qt stub) plus "Go to my profile / stats" AniList links — AniList web links suffice initially.
- NAV-12 [LATER] Now Playing as a top-level sidebar page (v1 ViewContent 0) — collapsible into NP bar + Home.
- NAV-13 [SKIP] Drag anime onto status tabs / search box / sidebar Torrents (v1) — context menu covers; drag-drop bloat.
- NAV-14 [SKIP] Tray menu submenus Folders / Services / External links — redundant clutter.
- NAV-15 [SKIP] Services menu with MyAnimeList/Kitsu submenus; View radio menu duplicating sidebar; File menu duplicates.

## LIST: anime list page (status pages)

- LIST-01 [CORE] Status views via sidebar children with counts; rewatching entries appear under Watching; "all" list view.
- LIST-02 [CORE] Table view: columns Title, Progress, Duration, Rewatches, Score, Average, Type, Season, Started, Completed, Last updated, Notes; header show/hide, reorder, resize, persisted; Reset to defaults (v1 header menu; Qt code-only); status icon column (v1).
- LIST-03 [CORE] Sorting: header click, Sort menu (Title, Progress, Duration, Rewatches, Score, Average, Type, Season, Started, Completed, Last updated, Notes), per-column default direction, persisted; v1 secondary sort.
- LIST-04 [CORE] Cards view (Qt-only): poster grid, progress overlay, summary "Type · N eps · Season · Score", genres/studios lines, 5-line synopsis; View menu List/Cards persisted.
- LIST-05 [CORE] Progress cell: painted bar watched/total; unknown total ratio 0.8.
- LIST-06 [CORE] Hover quick actions in progress cell (-1/+1 episode, score dropdown); Ctrl+=/Ctrl+- and numpad increment/decrement.
- LIST-07 [CORE] Inline score editing using AniList score system (POINT_100/10_DECIMAL/10/5/3) — spinbox or combo; Ctrl+0..9 sets score in tens.
- LIST-08 [CORE] Text filter on title/synonyms (romaji/english/native) bound to global search box; "No items found." empty state.
- LIST-09 [CORE] Row interactions: Enter/double-click opens details, middle-click plays next, right-click context menu, multi-select (Ctrl/Shift, Ctrl+A), Del removes, Ctrl+C copies titles, Ctrl+O opens folder.
- LIST-10 [CORE] Persist list state (sort column/order, view mode, column layout) in session file.
- LIST-11 [LATER] Progress bar extra segments: available-in-library, aired-estimated; missing-episodes/airing tooltips — needs library index.
- LIST-12 [LATER] Highlight rows with next episode in library, optional float-on-top; now-playing row play icon — needs availability index.
- LIST-13 [LATER] Advanced filter syntax (`id: eps: title: genre: producer: tag: note: type: season: year: rewatch: duration: score:` with `= >= > <= <`); v1 only.
- LIST-14 [LATER] Group view while typing (per-status groups plus "Not in list" remote results) — Search page covers this.
- LIST-15 [LATER] Configurable double-click / middle-click actions (nothing, edit, open folder, play next, info, page) — see SET-APP-04.
- LIST-16 [LATER] Export list as Markdown (`animelist_<epoch>.md`, per-status headings) with folder picker and status message.
- LIST-17 [LATER] List tooltips (Title, Season dates, Last updated absolute, Notes) — polish.
- LIST-18 [SKIP] Export as MyAnimeList XML (`update_on_import`) — MAL format; AniList-only.
- LIST-19 [SKIP] Per-status filter dropdown duplicates for Kitsu partial library — Kitsu-only.

## MEDIA: anime context menu and details dialog

- MEDIA-01 [CORE] Context menu core: Details (Enter), Search (fills search box), Refresh (search context), Open on AniList (adult flag honoured), Open folder, Play submenu, Copy.
- MEDIA-02 [CORE] Add to list submenu (Watching, Completed, Paused, Dropped, Planning) for not-in-list anime; list-status change for entries.
- MEDIA-03 [CORE] Edit... (single) opens details dialog on List tab; Remove... with confirmation listing titles.
- MEDIA-04 [CORE] Set as now playing... (manual match of unidentified playing media; adds detected title as user synonym) — see MATCH-11.
- MEDIA-05 [LATER] External search links: AniDB, Anime News Network, Reddit episode discussion, Wikipedia, YouTube (trailer id else search) — convenience.
- MEDIA-06 [LATER] Batch Edit submenu: date started (clear/set to airing start), date completed (clear/airing end/last updated), Episode..., Notes..., Score, Status — multi-select power feature.
- MEDIA-07 [LATER] Copy Title(s)/Link(s), Invert selection, "Torrents" submenu entry (Qt stub) — minor.
- MEDIA-08 [SKIP] Kitsu and MyAnimeList entries in External/Search menus; MAL/Kitsu web-links menus.
- MEDIA-09 [CORE] Details dialog Details tab: titles, synonyms, type, episodes, duration (non-TV), status, season, score, genres, tags, studios, producers, HTML synopsis, poster click opens AniList, alternative titles header.
- MEDIA-10 [CORE] List tab (only if in list): episodes watched (max=count), times rewatched, status, score (AniList format), start/finish dates with checkboxes, rewatching, notes; rewatch toggle resets progress, Completed auto-fills progress.
- MEDIA-11 [CORE] Settings tab: display title override, recognition synonyms (one per line), library folder + Browse.
- MEDIA-12 [CORE] Dialog behaviour: modeless, multiple open, geometry/splitter persisted, F5 refresh, auto-refetch when stale.
- MEDIA-13 [LATER] Torrent-search title override and "use first alternative title to search torrents"; fansub group preference (v1) — tied to TOR.
- MEDIA-14 [SKIP] Separate v1 "Anime Information" popup vs Now Playing modes — Qt MediaDialog unifies.

## SRCH: search page

- SRCH-01 [CORE] Remote AniList search: text + filters Year (current+1..1940), Season, Type (TV, OVA, Movie, Special, ONA, Music), Status (Airing, Finished, Not yet aired), List status (local filter); Enter or filter change triggers; paginated accumulation.
- SRCH-02 [CORE] Sort (Title, Duration, Average, Type, Season, Started; SEARCH_MATCH for text), view List/Cards (default Cards), defaults year/season/TV and sort Average desc, persisted; Esc clears combo.
- SRCH-03 [CORE] Results carry list state (in list/not) and support full context menu; "No results found" empty state.
- SRCH-04 [LATER] Additional AniList filters: genre, tag, minimum average score, adult toggle (SEA `ListAnime`) — new; cheap after MVP.
- SRCH-05 [LATER] Ctrl+Enter local-only title search (v1) — LIST-08 filter suffices.

## SEAS: seasons browser (v1)

- SEAS-01 [CORE] Season definitions with AniList shifted seasons (Winter = Dec-Feb), date ranges, prev/next, unknown sorts as future — used by Search filters.
- SEAS-02 [LATER] Seasons page: prev/next, season selector (latest 2, per-year to 2010, decades), Refresh data — Search covers season browsing at MVP.
- SEAS-03 [LATER] Group by (Airing status/List status/Type), Sort by (Airing date/Episodes/Popularity/Score/Title), View (Images/Details tiles) persisted.
- SEAS-04 [LATER] Season tooltips, middle-click page open, context menu, empty-state texts, text filter.
- SEAS-05 [LATER] Season review: drop NSFW, out-of-range start dates, add list items in range; refresh if >20 items lack data.
- SEAS-06 [SKIP] v1 in-memory SeasonDatabase file/format and MAL season endpoint — AniList season query replaces.

## HIST: history and sync queue

- HIST-01 [CORE] History page: "Queued for update" plus "History" groups; columns Title, Details (episode/score/status/dates/add/remove), Last modified; details on double-click; sidebar counter = queue length.
- HIST-02 [CORE] History log row added on every saved episode change; Remove entry (confirm); Clear history; Clear queue (confirm, warns unsynced changes lost).
- HIST-03 [LATER] Clear queue "Merge" option (apply queue locally without sync); edits blocked while update in progress (v1).
- HIST-04 [LATER] History size cap setting (`history.limit`) — retention tuning.

## STAT: statistics (v1 only)

- STAT-01 [LATER] Statistics page: anime count, episodes watched (incl. rewatches), time spent, time to complete (planned), mean score, deviation.
- STAT-02 [LATER] Score distribution bar chart (10 bars, format-aware labels).
- STAT-03 [LATER] Local database stats (image files, torrent files + sizes) — pairs with cache clearing.
- STAT-04 [SKIP] Taiga connection counters, uptime, "Tigers harmed" — joke/noise.

## LIBR: library folders, scanning, playing files

- LIBR-01 [CORE] Multiple library folders: add (picker) / remove / dedupe, case-insensitive prefix check, tolerate missing (unmounted) folders.
- LIBR-02 [CORE] Recursive video discovery (`walkdir`): extension list, skip `._*`, follow symlinks with visited set, skip hidden, min file size (default 10 MiB).
- LIBR-03 [CORE] On-demand `findEpisode` / `findFolder` via matcher (Qt scanner); per-anime folder assigned when identified/played, cleared when missing.
- LIBR-04 [CORE] Play next episode (watched+1, wraps to 1 when complete) opening default player; "Could not find episode" message; open folder (`xdg-open`/`open`/`explorer`).
- LIBR-05 [LATER] Persistent available-episodes index (per-anime bitmap, next-episode path cache), scan menu, startup scan, periodic 30 min rescan.
- LIBR-06 [LATER] Play last episode, random episode (no spoilers: <= watched+1 unless completed), episode picker submenu, random anime (list, next available, not completed/dropped), next of last watched, Start new rewatch.
- LIBR-07 [LATER] Folder watching for library changes (v1 `ReadDirectoryChangesW`) -> repl: `notify` crate with debounce; assign/clear folders, update index.
- LIBR-08 [LATER] Library page (Qt): location combo, file tree with Anime/Episode columns, rename (F2), delete to trash, refuse executables, Details — Library folders + list cover MVP.
- LIBR-09 [LATER] Launch with custom media player path instead of OS default (`recognition/mediaplayers/launchpath`) — niche.
- LIBR-10 [LATER] Folder name -> anime assignment on scan (`OnDirectory` identifies dirs without episode checks) — needs persistent scan.
- LIBR-11 [SKIP] Win32 `FindFirstFile` search and `FileSearch` class — walkdir replaces.

## NP: now playing and list-update session

- NP-01 [CORE] Now Playing bar: 64 px poster, title (click = details, right-click = menu), "Watching · Episode N/M · title", status row with icon, tooltip (player, episode title, group); hidden when idle.
- NP-02 [CORE] Update session state machine: Idle, Denied, Countdown (mm:ss), WaitingForClose, Confirming, Committed, Cancelled; resets per new media; delay 10-3600 s default 120; immediate when delay 0.
- NP-03 [CORE] Update decision: Deny (outside library, invalid episode, already watched), Confirm (skips ahead), else Allow; status texts per reason.
- NP-04 [CORE] Triggers: after delay or on player close (after delay); no percent-watched logic in Taiga.
- NP-05 [CORE] Buttons: Update now / Cancel; Update to N / Ignore; Update (after cancel); v1 status-bar countdown with Cancel.
- NP-06 [CORE] Entry mutation on commit: watched=n, start date at ep 1, completion date at last ep, rewatch finish increments count, status Completed/Watching; StartWatching adds absent anime and fetches metadata.
- NP-07 [CORE] Confirm-required update raises notification when window inactive (Qt "Confirm list update").
- NP-08 [LATER] Pause countdown while player unfocused (`pauseWhenUnfocused`, v1 `checkplayer`) — needs cross-platform focus detection.
- NP-09 [LATER] Percent-watched trigger from playback position/duration (MPRIS, mpv IPC) — new, Taiga lacks; Seanime uses 80% completion.
- NP-10 [LATER] "Ask for confirmation" mode with keep-status / change-status choices and "don't ask again" (v1 dialog).
- NP-11 [LATER] Home/idle dashboard: Continue Watching (up to 20), watched last week, new episodes in library, Recently Started / Finished / Upcoming airing (AniList airing schedule).
- NP-12 [LATER] Unrecognized-media candidate picker with scores and "Not in the list? Search for more" (v1 Now Playing page).
- NP-13 [LATER] Recognition notifications: notify on recognized/not recognized, go-to-Now-Playing options, format string with title/episode/group.
- NP-14 [LATER] Tray badge and tooltip reflect playing state — needs tray (SHELL-07).
- NP-15 [SKIP] Seanime AutoPlayNext player-queue append and manual streaming tracking — SEA torrent-streaming features, out of scope.

## DET: media detection

- DET-01 [CORE] Detector trait + poll loop (interval 1-60 s, default 3), enable toggle, reset on no media; prefer previously tracked window.
- DET-02 [CORE] Linux backend: MPRIS over D-Bus (`xesam:url/title`, PlaybackStatus, Position/Length) plus `/proc/<pid>/fd` open-file scan -> repl of anisthesia `open_files`.
- DET-03 [CORE] Windows backend: enumerate windows/handles with `players.anisthesia` data (window class, exe, open_files, window_title regex), UI Automation for browsers.
- DET-04 [LATER] macOS backend: AppleScript/MediaRemote/Accessibility + `lsof -p` for open files — after Linux/Windows validated.
- DET-05 [CORE] Media-info extraction: File first non-empty, Url last, Title first (window title overrides page title), Tab ignored; discard non-video files; parse file name then parent dirs.
- DET-06 [CORE] Title validation: video extension required, audio extensions rejected, OP/ED/PV/preview types rejected, library-only check.
- DET-07 [CORE] Player list: enable/disable per player name; Default vs web-browser type; data file with 43 players (5KPlayer ... Windows Media Player) as shipped defaults.
- DET-08 [CORE] Streaming detection (default off): browsers via MPRIS/UIA, junk-title cleanup ("New Tab", "Private Browsing", " - Audio playing"), reuse previous title across background-tab changes, URL+title regex provider table as data file, delimiter " " only.
- DET-09 [LATER] Streaming providers to ship: YouTube, Plex, Jellyfin, Bilibili, ADN, ANN, Tubi, Roku, VIZ — keep as data-file entries.
- DET-10 [LATER] Add current services (Crunchyroll, HIDIVE, Netflix, etc.); v1 has keys but no patterns — new data.
- DET-11 [SKIP] Defunct providers: AnimeLab, Funimation, VRV, Wakanim, Veoh, Yahoo View.
- DET-12 [LATER] User override of players/providers data file (v1 `data/players.anisthesia` merge) — power users.
- DET-13 [LATER] Player backends with real playback state: mpv IPC socket, VLC HTTP, MPC-HC HTTP, IINA — SEA; enables percent trigger.
- DET-14 [LATER] Player focus detection (only Windows in Qt; others return true) — pairs with NP-08.
- DET-15 [SKIP] Windows-only player entries with no Linux/macOS analog (window class names, Windows Media Player, Winamp) kept only in Windows data.
- DET-16 [SKIP] v1 Anitomy-specific ignored-strings and delimiter options — habari has no such options.

## MATCH: recognition, parsing, scanner matcher, hydrator (Seanime replaces Taiga)

- MATCH-01 [CORE] Habari parser port: tokenizer (full-width normalize, char classes, kinds), keyword tables, season/episode/title/release-group/formatted-title stages, cleanNumber, fixpoint instead of `goto`.
- MATCH-02 [CORE] Habari golden tests: 218 `data.json` cases plus parser/tokenizer unit tables (skip `failing.json`).
- MATCH-03 [CORE] LocalFile parse: strip library prefix, filename + folder-below-root parse, ParsedData uses FormattedTitle, season/episode/part singles vs ranges.
- MATCH-04 [CORE] Title variations: file/folder titles, season and part expansions (Season N, SN, 2nd Season, Part, Cour, Roman), folder-title combos, ignored folder names, parent-folder titles with -2.0 penalty.
- MATCH-05 [CORE] Candidate media set: user's AniList collection plus one-hop relations (PREQUEL/SEQUEL/SPIN_OFF/ALTERNATIVE/PARENT; TV/MOVIE/OVA/SPECIAL); NormalizedMedia helpers (titles, current episode count = nextAiring-1).
- MATCH-06 [CORE] MediaContainer: normalized-title cache, token index (with short adjacent-token joins), Latin-only synonym filter; `NormalizeTitle` (season/part/year/clean base/denoised).
- MATCH-07 [CORE] Matcher scoring: title compare (exact 15, normalized 14, token, Dice), season/part/year/format scores, threshold 6.0, deterministic tie-break by collection order then id; byte-length parity.
- MATCH-08 [CORE] Helper library: ExtractSeasonNumber/PartNumber/Year, ValueContains{Season,Special,NC,Batch,IgnoredKeywords}, ExtractNCType, resolution normalize, EfficientDice, `strsim`.
- MATCH-09 [CORE] File format type detection (NC, OVA, Special, Movie, Extras/Specials folder) feeding format score.
- MATCH-10 [CORE] Hydrator: episode/AniDB-episode assignment for main, NC (OP/ED), special (S-numbering), movie, unnumbered, episode 0 (progress = Episode+1), batch ranges.
- MATCH-11 [CORE] Manual match/unmatch on unrecognized files and playing media; user synonyms saved (highest priority, non-main titles), display-title override, service synonyms.
- MATCH-12 [CORE] Now-playing matching: run habari + matcher against collection on the detected file/title (no prior scan needed); falls back to scanned local-file lookup by path.
- MATCH-13 [CORE] Episode validation vs episode count: unknown count passes; batch/no-episode rules; number 0 handling; AniList airing count used for currently-airing shows.
- MATCH-14 [LATER] Absolute -> relative episode numbering via media tree (prequel/sequel walk) and mapping data (Animap offset, part-relative normalization) — external mapping dependency.
- MATCH-15 [LATER] Taiga anime-relations.txt redirection (rules keyed by AniList id column, `!` dual rules, updater from GitHub) — alternative to Animap; see Open questions.
- MATCH-16 [LATER] Lock / ignore / unmatch actions, persistent LocalFile store, scan summary and progress events, shelving of unmounted drives.
- MATCH-17 [LATER] Config regex matching rules (path -> media id) and hydration rules (episode calc expressions) — power-user overrides.
- MATCH-18 [LATER] Auto-scanner: watcher-triggered rescan with debounce, skip locked/ignored — needs persistent scan.
- MATCH-19 [LATER] Discrepancy handling (AniList vs AniDB episode counts: episode-0, specials) — pairs with MATCH-14.
- MATCH-20 [SKIP] Taiga Anitomy-based recognition (v1 trigram/Jaro-Winkler score, v2 exact normalized lookup, ExtendAnimeTitle) — Seanime matcher replaces.
- MATCH-21 [SKIP] Seanime enhanced scan (MAL search, offline DB), legacy Levenshtein/Jaccard matcher, plugin hooks.
- MATCH-22 [SKIP] Auto-adding unmatched media to AniList Planning after scan — surprising list mutation.

## SYNC: AniList service and sync engine

- SYNC-01 [CORE] AniList GraphQL client: Viewer, Media, MediaListCollection (full list), MediaSearch (Page, season/year/format/status/sort), SaveMediaListEntry (dirty fields only), DeleteMediaListEntry (404 = success).
- SYNC-02 [CORE] Auth: OAuth implicit grant with Seiton's own client id; token stored in OS keyring; Viewer name and score format read; expiry message asks re-authorize.
- SYNC-03 [CORE] Local-first dirty-field queue: per-anime bitmask, merged pushes, 10 s settle, 5 min retry, oldest first, add/update/delete, reconcile with in-flight edits, retry count/last error.
- SYNC-04 [CORE] Synchronize: push queue before pull; pull whole list only when queue empty; prune server-missing entries not queued; public-list read by username when unauthenticated.
- SYNC-05 [CORE] Status/enum mapping (CURRENT/REPEATING, PLANNING, PAUSED...; formats, media status), 0-100 internal score, fuzzy dates, HTML description strip, main-studio split, non-JP native title as synonym.
- SYNC-06 [CORE] Metadata staleness (1 week finished / 1 hour otherwise) and refetch; 404 invalidates anime unless queued.
- SYNC-07 [CORE] HTTP layer (reqwest): User-Agent, timeouts, proxy (HTTP/SOCKS5), Cloudflare/DDoS-guard error text, GraphQL error and validation message rewriting.
- SYNC-08 [CORE] Client-side rate limiting and 429 backoff (Taiga has none; SEA uses 5 req/10 s) — required for AniList.
- SYNC-09 [CORE] Auto-sync toggle (`sync.enabled`), sync at startup, "queued for update" when unauthenticated.
- SYNC-10 [LATER] Airing schedule queries (previous/upcoming episodes, recently aired) for dashboard and estimates.
- SYNC-11 [LATER] Failed-update notification with click-to-retry (v1 "Update failed" balloon).
- SYNC-12 [LATER] Adult-content handling: isAdult flag, NSFW hide/show setting.
- SYNC-13 [SKIP] MyAnimeList service: OAuth2 PKCE, REST v2, client id, rating names, `Authorize...`, PIN dialogs, upcoming link, not-approved balloon.
- SYNC-14 [SKIP] Kitsu service: password grant, JSON:API, rating systems, partial library, "Categories" label, profile URL.
- SYNC-15 [SKIP] Multi-service switching (confirm, clear local DB, queue-empty check) and per-service id maps — single service.

## DATA: storage, cache, model

- DATA-01 [CORE] SQLite (`rusqlite`) store: anime cache, list entries, per-anime settings (display title, folder, synonyms), history, queue; version meta; in-memory maps; change signals.
- DATA-02 [CORE] Model: Anime details, list entry, enums (Status, Type, AgeRating, list Status), FuzzyDate with partial parts, kMaxEpisodeCount 1900, unknown count -1.
- DATA-03 [CORE] Derived helpers: airing status (JST), estimate episode count/length/last aired, isNsfw, preferredTitle (romaji/english/native fallbacks), progress ratio.
- DATA-04 [CORE] Image cache: disk + memory, async load, `If-Modified-Since` revalidation, retry cooldown, 404 clears URL; AniList `coverImage.extraLarge`.
- DATA-05 [CORE] Config files: settings, accounts (tokens to keyring), session (UI state) as JSON; per-OS data dir (`dirs` crate).
- DATA-06 [LATER] Portable mode (data next to exe) — packaging option.
- DATA-07 [LATER] Cache management: clear history, images, torrent files, torrent history with sizes (v1 Cache page).
- DATA-08 [SKIP] v1 XML databases (`anime.xml`, `history.xml`, per-user folders) and `.new` write-swap — SQLite/JSON replace.

## TOR: torrents and RSS (v1 only; Qt stub)

- TOR-01 [LATER] Feed fetching + RSS 2.0 parse (namespace elements), per-source extraction (size, seeders, magnet, info link) for Nyaa.si, AnimeTosho, SubsPlease, TokyoTosho, AniDex.
- TOR-02 [LATER] Examine pipeline: habari parse, matcher identify, category Anime/Batch/Other, mark new episodes (episode > watched), then filters, archive filter, state sort.
- TOR-03 [LATER] Filter engine: elements (meta, user, episode, file), operators, actions discard/select/prefer, match all/any, discard options, anime scope, weak/strong prefer, two passes.
- TOR-04 [LATER] Filter presets (fansub, bad video keywords, new versions, select watching, airing planned, discard dropped, deactivate not-in-list, discard watched, prefer 1080p), wizard UI, import/export, quick filters from context menu.
- TOR-05 [LATER] Torrents page: grouped checkable list, columns, mark/discard/download-marked, countdown, status messages, alt-row tints, context menu.
- TOR-06 [LATER] Auto-check interval 10-3600 min, new-item action (notify / download immediately), notification.
- TOR-07 [LATER] Download: queued, magnet-or-.torrent validation, sort by episode/date, save path, archive of downloaded titles (cap 1000).
- TOR-08 [LATER] Client launch with per-anime save path (aria2, Deluge, PicoTorrent, qBittorrent, Transmission, uTorrent) -> repl: `Command`, `xdg-open`/`open`, or SEA-style qBittorrent/Transmission API.
- TOR-09 [LATER] Per-anime torrent search (feed search URL with `%title%`, context "Search for more torrents"), SEA smart-query builders (season/part queries).
- TOR-10 [LATER] Fansub group preference per anime (v1) and resolution filters.
- TOR-11 [SKIP] Defunct or dead feeds: nyaa.net, Pantsu, minglong, ShanaProject, acgnx, AnimeBytes title hack.
- TOR-12 [SKIP] SEA provider-extension runtime (goja), auto-select scoring profiles, auto-downloader rules, torrent file analyzer — duplicates Taiga filters; heavy.
- TOR-13 [SKIP] Default qBittorrent Windows path and Windows default `.torrent` handler lookup.

## SHARE: sharing / announce (v1 only)

- SHARE-01 [LATER] Discord Rich Presence (title, episode, elapsed, service icon, "View Anime" button; toggles for username/group/time) -> repl: `discord-rich-presence` crate; needs own app id.
- SHARE-02 [LATER] HTTP announce: POST url-encoded format string on start/update/stop (`playstatus`), fire-and-forget.
- SHARE-03 [LATER] Format script language: `%vars%` (title, episode, total, score, image, group, ...) and `$functions()` (if, equal, pad, replace, ...), Add/preview editor; also used by filters and notify format.
- SHARE-04 [LATER] Sharing master toggle, per-provider enable; private entries never announced.
- SHARE-05 [SKIP] mIRC via DDE (`FindWindow`, channels, /me action, test connection) — Windows DDE, niche.
- SHARE-06 [SKIP] Twitter announce (keys and menu item only, no code path) — dead service.
- SHARE-07 [SKIP] Manual Announce submenu items and IRC colour-code helper menus — mIRC-only.

## SET: settings dialog pages (Zeron-styled settings)

- SET-GEN-01 [CORE] Settings shell: page tree, title, sections/cards (ZER `settings/widgets`), OK/Cancel apply-all; persisted in JSON.
- SET-ACC-01 [CORE] Accounts: AniList username, authorize/re-authorize (token), create-account link, score-format display.
- SET-ACC-02 [CORE] Enable automatic synchronization; sync at startup.
- SET-ACC-03 [SKIP] Service selector plus Kitsu (email, username, password, tokens) and MAL (username, tokens) groups.
- SET-APP-01 [CORE] Title language (Romaji default / English / Native).
- SET-APP-02 [LATER] Appearance: colour scheme (System/Light/Dark), accent, surface, font — maps UI-16..19.
- SET-APP-03 [LATER] List actions: double-click and middle-click (nothing, edit, open folder, play next, info, page); default info / play next.
- SET-APP-04 [LATER] List appearance: highlight next-episode-available, float highlighted on top; progress shows aired estimate and library-available.
- SET-APP-05 [LATER] Startup: autostart, start minimized, check for updates, scan library at startup; tray: close/minimize to tray.
- SET-APP-06 [LATER] External links editor (`Name|URL`, `-` separator) with curated defaults (AniChart, trace.moe, etc.).
- SET-APP-07 [SKIP] Qt Style factory (`app.style`), "restart to apply" scheme note; MALgraph/Senpai/Monthly.moe default links.
- SET-LIB-01 [CORE] Library folders list: add/remove, drag-and-drop hint.
- SET-LIB-02 [LATER] Detect new files/folders under library (watch) — see LIBR-07.
- SET-REC-01 [CORE] Enable media detection; detection interval 1-60 s.
- SET-REC-02 [CORE] Validation: ignore files outside library; ignore/confirm episode ahead of next.
- SET-REC-03 [CORE] List update: delay, wait-for-close trigger, pause when unfocused, ask for confirmation.
- SET-REC-04 [LATER] Behavior on recognized / not recognized: notify me, go to Now Playing.
- SET-REC-05 [CORE] Media players page: checkable list with select-all.
- SET-REC-06 [CORE] Streaming page: enable, browsers list (Chrome/Firefox/Opera + others), provider checklist.
- SET-SHARE-01 [LATER] Discord: update rich presence, show username, show group, show elapsed; HTTP: enable, URL, edit format.
- SET-SHARE-02 [SKIP] mIRC page (service name, channels, /me, multiserver) and Twitter keys.
- SET-TOR-01 [LATER] Discovery: feed picker/presets, search feed, auto-check, interval, new-item action.
- SET-TOR-02 [LATER] Downloads: sort, use anime folder, fallback folder, subfolder, open client (default/custom), magnet.
- SET-TOR-03 [LATER] Filters list: enable, per-filter toggle, add/delete/move/import/export/reset.
- SET-ADV-01 [CORE] Proxy: type (HTTP/SOCKS5), host, port, username, password (masked).
- SET-ADV-02 [LATER] Advanced list: episode notification format, library file-size threshold, media player launch path, torrent archive limit, download path, use magnet links.
- SET-ADV-03 [SKIP] Advanced: certificate-revocation toggle, reuse connections, UI theme, ignored strings, parent-dir lookup, Kitsu partial library, Discord app id.

---

## Open questions (product owner)

1. Platforms at MVP: Linux + Windows detection only, or macOS too (DET-04)? MPRIS covers Linux browsers; Windows/macOS browsers need UIA/AppleScript or an extension.
2. AniList OAuth: register a Seiton client id; implicit token paste (Taiga) vs loopback redirect capture. Which UX?
3. Absolute/season-relative episode numbers: depend on external mapping service (SEA's Animap), use anime-relations.txt (MATCH-15), or defer entirely?
4. Torrents in scope for v1.0? Recommendation LATER; if kept, filter engine (Taiga) vs rules (Seanime) and which client API.
5. Persistent scanned-file store (SEA LocalFile with lock/ignore) vs on-demand Taiga-style lookup: acceptable MVP cost?
6. Frosted glass forces the zeronsh/zui gpui fork; accept fork dependency and opaque Linux window?
7. Light theme, accent presets, command palette: all after MVP, or one promoted?
8. Percent-watched update trigger (new vs Taiga's time delay) — promote from LATER?
9. Import path from existing Taiga installs (SHELL-14): needed for launch audience?
10. Adult content default (show/hide) and "Private" list flag exposure.
11. Streaming provider set to ship and who maintains the data file; browser extension as later alternative.
12. Licence check for ported code (Taiga, Seanime, habari, Zeron assets) before copying; Solar Icons attribution page.
13. Discord Rich Presence: register own Discord application and assets.

## Counts

| Area | CORE | LATER | SKIP | Total |
|---|---|---|---|---|
| SHELL | 5 | 9 | 9 | 23 |
| UI | 15 | 7 | 4 | 26 |
| NAV | 7 | 5 | 3 | 15 |
| LIST | 10 | 7 | 2 | 19 |
| MEDIA | 8 | 4 | 2 | 14 |
| SRCH | 3 | 2 | 0 | 5 |
| SEAS | 1 | 4 | 1 | 6 |
| HIST | 2 | 2 | 0 | 4 |
| STAT | 0 | 3 | 1 | 4 |
| LIBR | 4 | 6 | 1 | 11 |
| NP | 7 | 7 | 1 | 15 |
| DET | 7 | 6 | 3 | 16 |
| MATCH | 13 | 6 | 3 | 22 |
| SYNC | 9 | 3 | 3 | 15 |
| DATA | 5 | 2 | 1 | 8 |
| TOR | 0 | 10 | 3 | 13 |
| SHARE | 0 | 4 | 3 | 7 |
| SET | 11 | 12 | 4 | 27 |
| **Total** | 107 | 99 | 44 | 250 |
