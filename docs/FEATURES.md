# Seiton master feature index

Seiton = Rust + GPUI, offline-first reimplementation (MVP Windows; Linux/macOS later) of Taiga. AniList only. Zeron look (frosted dark glass, Geist, Solar icons, sidebar + inset card). Seanime matching (habari port, scanner matcher, hydrator). Everything else follows Taiga.

Legend: `[CORE]` MVP, `[LATER]` keep after MVP, `[SKIP]` drop. `v1` = legacy Win32 Taiga (full feature set), `Qt` = Taiga Qt rewrite, `SEA` = Seanime, `ZER` = Zeron. `-> repl:` marks the cross-platform replacement of a Windows mechanism. Reasons (LATER/SKIP) are terse by design.

Status (CORE and LATER items, audited against `main` in #15): `[done]`, `[partial]` or `[open]`. An "Audit:" note at the end of an item says what is missing and names the open issue or PR that tracks it. A feature an open PR is about to deliver still counts as partial or open.

Principles: offline-first (everything works offline, DATA-09), MPV-only playback detection (DET), AniList only, Windows MVP with platform modules.

Sources: taiga_gui.md (A=Qt, B=v1), taiga_core.md, seanime_matching.md, zeron_design.md, menu.xml.

---

## SHELL: application shell, window, platform integration

- SHELL-01 [CORE] [done] Single instance: second launch focuses the running window (Qt: shared memory + local socket) -> repl: interprocess/single-instance crate.
- SHELL-02 [CORE] [done] Main window: default size, minimum size, geometry + maximized state persisted, centered first run (v1 960x640, Qt 1024x700, ZER 1320x880 min 900x600).
- SHELL-03 [CORE] [done] First-run flow on Home: 1. log in with AniList or continue without, 2. add a library folder or later. Shows once on a new install (`settings.onboarded`, #155).
- SHELL-04 [CORE] [done] Native OS notifications (replace v1 balloons/Qt tray balloon): confirm-update, unrecognized media, update failed, new episodes downloading; click focuses window/page.
- SHELL-05 [CORE] [done] File logging to daily log in data dir; warn threshold, debug with `--debug`.
- SHELL-06 [LATER] [done] CLI flags `--debug`, `--verbose` (v1 also `allowmultipleinstances`) — diagnostics only, not MVP.
- SHELL-07 [CORE] [done] Tray icon: Open / Settings / Exit menu, click restores window, green/red recognized badge (Qt), tooltip "Watching: title #ep" (v1) -> repl: `tray-icon` (Windows/macOS) and `zbus` StatusNotifierItem + DBusMenu (Linux, host-checked so stock GNOME stays safe). Promoted by decision. App icon: #18, PR #90.
- SHELL-08 [CORE] [done] Close-to-tray, minimize-to-tray, start minimized — depends on SHELL-07; promoted by decision. On Linux X11 uses native unmap/remap (`x11rb`); on Wayland closes and reopens the window (compositor-triggered minimize cannot be detected over `xdg-shell`).
- SHELL-09 [LATER] [done] Autostart at login (v1 registry) -> repl: XDG autostart / LaunchAgent / Run key — polish.
- SHELL-10 [LATER] [done] Window title shows playing anime "#ep (out of range)" (v1) — polish.
- SHELL-11 [LATER] [done] About dialog: version, links, author, contributors, third-party licenses (Seiton-specific credits + required OFL/CC BY/Apache notices).
- SHELL-12 [LATER] [done] Update check via GitHub releases API (v1 `update.php`) — unauthenticated `/releases/latest` check verified working now that the repository is public (#16).
- SHELL-13 [SKIP] Localization: Seiton is English only. The unused catalog plumbing and the Language setting were removed (#25).
- SHELL-14 [SKIP] Import existing Taiga data — importing is not a thing; AniList sync brings the list over. The import was removed (#153).
- SHELL-15 [SKIP] Windows Mica backdrop + dark titlebar, window snapping (`win::Snappable`) — ZER custom titlebar/glass replaces.
- SHELL-16 [LATER] [done] In-app updates (#362): releases publish a signed `SHA256SUMS.txt` (`SHA256SUMS.txt.sig`, Ed25519 via `UPDATE_SIGNING_KEY`); Seiton verifies signature and SHA-256 before updating Windows installer (`setup.exe /SILENT /SP- /relaunch=1`), Windows portable (`.zip` swap) or Linux AppImage (atomic replace), falling back to Open release page for `.deb`/tarball/source builds. One-time notification per release; background auto-download is off by default.
- SHELL-17 [SKIP] `update.php` call that sends username/service to taiga.moe — privacy leak.
- SHELL-18 [SKIP] Easter egg "Orange" (Beep melody, title change), Twitter "Tigers harmed" stat.
- SHELL-19 [SKIP] Debug build Debug button/menu, dropped-file parse test, `debug:` filter.
- SHELL-20 [SKIP] Qt-only plumbing: translator, QSS, Qt style factory, non-left double-click swallowing, single-instance shared memory.
- SHELL-21 [SKIP] Windows taskbar progress/list, `WM_TASKBARCREATED`, TaskDialog/Rebar/SysLink/RichEdit controls — Win32 widget toolkit.
- SHELL-22 [SKIP] Taiga-specific Donate and Support links (taiga.moe) — replace with Seiton links in About.
- SHELL-23 [SKIP] v1 housekeeping timers (60 s list redraw, 10 min image-cache free, 10 s stats) — reactive GPUI state replaces.
- SHELL-24 [CORE] [done] Platform layering: MVP target Windows; Windows-only APIs (pipes, tray, registry) only inside platform modules behind traits so Linux/macOS follow; Linux opaque window accepted, macOS later (until then an experimental, unsigned `.dmg`, opt-in per release, #263). Audit: Linux/macOS packages: #20, PR #93.

## UI: Zeron design system and visual shell

- UI-01 [CORE] [done] Shell layout: unified custom titlebar, animated sidebar that drags to resize and snaps closed (an icon rail below 1100 px), main content as inset rounded card over glass (ZER shell, PANEL_RADIUS 10).
- UI-02 [CORE] [done] Frosted-glass surfaces via zeronsh/zui gpui fork (BackdropBlur, EdgeFade); Linux window opaque (GLASS_ALPHA 1.0), macOS/Windows 0.80; the content card and Now Playing bar are frosted too (0.40 over the glass, light 0.45, #137).
- UI-03 [CORE] [done] Zeron Dark token set (oklch neutrals, indigo accent, danger/warning/success, ink/hairline/wash helpers, layout constants).
- UI-04 [CORE] [done] Typography: bundled Geist + Geist Mono (Regular, Medium and SemiBold: 6 TTF, OFL), optional bundled Libron (OFL), rem-based sizes, fallback fonts per OS.
- UI-05 [CORE] [done] Solar icon set (CC BY 4.0, tinted SVG), replaces Taiga Material Symbols; only icons Seiton needs.
- UI-06 [CORE] [done] Motion (docs/specs/MOTION.md): semantic tokens, exit animations (Presence), springs, hover and press washes on the shared widgets, sliding tab indicators, directional page entrances with scroll restore, smooth wheel scrolling, eased progress bars and value flashes, poster fade-in, skeletons, first-load stagger, card reveal fades, anime page parallax and episode page glide; all honour reduced motion (UI-19).
- UI-07 [CORE] [done] Component recipes as free fns over Theme: buttons (ghost/primary/danger), inputs, toggle switch, select/dropdown, menu rows, popover card, modal + scrim, tooltip, tabs, badges.
- UI-08 [CORE] [done] Thin auto-fading scrollbars, edge-fade scroll bands, virtualized lists (`list()`/ListState) for big lists.
- UI-09 [CORE] [done] Loaders: spinner, poster-loading spinner, skeleton rows/bars.
- UI-10 [CORE] [done] Inline notice chips (error/warning) and status strip (ZER 24 px) hosting sync/playback messages.
- UI-11 [CORE] [done] Client-side window controls: Linux self-drawn caption buttons, Windows 36 px caption buttons, macOS traffic lights. Audit: GNOME button layout: #21, PR #86.
- UI-12 [CORE] [done] Confirmation dialogs (remove entries, clear history/queue, delete file, cancel update) in ZER dialog style; input dialogs (episode, notes). Following UX.md 4.2, edits that can be taken back get an Undo toast instead of a dialog: single removes; an update that Now Playing's Undo took back can be made again with its watched button (NP-05). Dialogs stay for bulk removes, clearing history/queue, merging the queue and deleting files.
- UI-13 [CORE] [done] Poster image element: 2:3 cover crop, rounded mask, spinner while loading, progress overlay (Qt cards).
- UI-14 [CORE] [done] Formatting rules: list status names, airing status, type, "Winter 2024", durations "Nm", relative times, episode ranges, HTML synopsis stripping.
- UI-15 [CORE] [done] Third-party notices: Geist OFL, Solar CC BY attribution, Apache (gpui), MIT (Symbols) — licence compliance.
- UI-16 [LATER] [done] Light and dark themes. Since #161 the theme is a picked background and accent (any colours, eight presets); a light background gives a light theme. No OS following.
- UI-17 [LATER] [done] Accent presets (Zeron indigo, Orange, Amber, Green, Cyan, Blue, Pink) and Frosted/Opaque preference — theming polish. Tones are in-gamut oklch with contrast-checked text and fill (on_accent) per appearance (#138).
- UI-18 [LATER] [done] User font choice (System UI or installed family) and UI base size (12-20) — polish.
- UI-19 [LATER] [done] Reduced-motion option (System/On/Off), pause animations when backgrounded — accessibility polish.
- UI-20 [LATER] [done] Command palette (Ctrl/Cmd-K): jump to anime/page/action — ZER feature; not in Taiga.
- UI-21 [LATER] [done] User-remappable keybindings (gpui `actions!`, shortcuts settings page) — defaults ship at MVP.
- UI-22 [LATER] [done] macOS native app menus (`cx.set_menus`) — v1 menubar replacement on mac only.
- UI-23 [SKIP] Multi-theme library (30 built-ins) and VS Code theme importer — bloat.
- UI-24 [SKIP] Zeron syntax palette, terminal/markdown/diff/browser panes, sounds, file icons — app-domain specific.
- UI-25 [SKIP] Qt QSS light/dark themes, Material Symbols, v1 `data/theme/`, UI theme setting — ZER theme replaces.
- UI-26 [SKIP] Redundant v1 chrome: menubar toolbar band plus main toolbar, rebar, hand-drawn sidebar separators, F10/Alt menu hot-tracking.
- UI-27 [LATER] [done] Backdrop: accent light behind the top of every page (None, Light leak, Aurora, Lamp, Dot grid, Stars, Eclipse). Appearance previews each style with Soft or Bright strength and remembers its individual adjustment. Textures are painted on the CPU and cached.

## NAV: navigation, toolbar, search box, status bar, shortcuts

- NAV-01 [CORE] [done] Sidebar: Browse; Anime List with 5 status children and live counts (Watching, Completed, Paused, Dropped, Planning); History with pending-queue badge; Library; separators; sidebar toggle.
- NAV-02 [CORE] [done] Startup page: Anime List > Watching if non-empty, else Anime List; pages lazily constructed on first visit.
- NAV-03 [CORE] [done] Back/Forward history (Alt+Left/Right, mouse buttons XBUTTON1/2); duplicates moved to end; switching clears selection message.
- NAV-04 [CORE] [done] Titlebar/toolbar actions: main menu button (toggle detection/sync, Settings, Help, About via Settings > About, Exit), Synchronize (Ctrl+S, disables window while syncing); ZER titlebar cluster hosts them.
- NAV-05 [CORE] [done] Search: the titlebar's "Search or jump" box opens the command palette, which also searches AniList or this computer; the List, Browse and Schedule pages have their own toolbar field with per-page remembered text, a clear button, Ctrl+F / F3 focus, Esc clears and Enter searching AniList (Decisions 19).
- NAV-06 [CORE] [done] Status bar messages by priority (Sync, Export, Playback, Selection) + spinner: "Logged in as", "Synchronizing... (45%)", "Authenticating...", "Updating list entry...", queued-for-update, "Anime removed from database", export result, "Could not find episode #N", selection summary "N selected · N episodes · avg" (in the Anime List's batch bar, #95).
- NAV-07 [CORE] [done] Core global shortcuts: Ctrl+S sync, Ctrl+N play next, Ctrl+R play random, Ctrl+Shift+R play next of last watched, F5 refresh per page (list=scan episodes, history, browse, torrents, info), F1 help/support.
- NAV-08 [LATER] [done] Alt+1..9 opens library folder N; Ctrl+Tab / Ctrl+Shift+Tab cycles status tabs — power-user shortcuts.
- NAV-09 [SKIP] Toolbar "Library folders" and "External links" dropdowns — folders open with Alt+1..9 and on the Library page; external links were removed.
- NAV-10 [CORE] [done] Home page as dashboard (Qt stub "TODO"), see NP-11; promoted by decision.
- NAV-11 [LATER] [done] "AniList profile" web link in Settings > Account (for logged-in or public username); no titlebar profile button or stats link.
- NAV-12 [LATER] [done] Now Playing page: opens by itself for an episode played from Seiton, else from the bottom bar, Home hero, or launcher while playback (or a post-commit Undo / skip-ahead question) is active, and stays after a watched episode until the user goes elsewhere (NP-01), after which nothing leads back to it; no sidebar row and no idle page.
- NAV-13 [LATER] [done] Drag an anime (or the selection it is part of) from a card or row (Anime List, Browse, Home, Library, Now Playing) onto a list status in the sidebar, with Undo; an anime not on the list is added. The statuses that would change something light up while dragging and a folded Anime List opens; with the sidebar collapsed or an icon rail a small card with the statuses appears beside the page. Esc cancels. Not on the Schedule, where dragging sideways is for the days. Dragging onto the search box or Torrents (v1) stays dropped.
- NAV-14 [SKIP] Tray menu submenus Folders / Services / External links — redundant clutter.
- NAV-15 [SKIP] Services menu with MyAnimeList/Kitsu submenus; View radio menu duplicating sidebar; File menu duplicates.
- NAV-16 [CORE] [done] Sidebar "Schedule" entry opening the airing schedule page (AIR-*).

## AIR: airing schedule page

- AIR-01 [CORE] [done] Schedule page: day columns from today as timelines (local timezone, today highlighted) of airing times for list entries (Watching, Planning and Rewatching; the status filter is saved). The same list is what automatic downloads follow (TOR-06). Three days in view with large covers, or seven behind a switch, remembered. The days are one strip: dragging and sideways scrolling move it freely and a flick glides on; the arrow keys (a day, or a week with seven in view), the buttons, Today and the date picker land on a day.
- AIR-02 [CORE] [done] Toggle to show all currently airing anime (AniList AiringSchedule, paginated), with "in my list" marker and text filter.
- AIR-03 [CORE] [done] Per-entry episode number (and episode title when known), air time, countdown (d/h/m, ticks locally), aired/upcoming state, "N behind" pill on line 1 of the title. #438: three-day cards (Design B3, fixed height) show a download progress bar only while a download or active search runs, status left ("Searching", "Queued", speed · time left, "Paused", "On hold", "No match", client offline by client name, "Drive offline", short failure reason, "Downloaded", "Resume mm:ss", "Watched", or crossed-out icon when automatic downloads are off), and one shared split download button right (omitted when on disk or on a disconnected drive; "Retry in 9m" has a round arrow that tries now; a disabled button has no tooltip); seven-day cards keep their compact layout with the same words, icons and colours. A show that comes out all at once is one card ("Ep 1–10").
- AIR-04 [CORE] [done] Cached offline (DATA-11): last schedule shown with "as of" stamp and offline banner; refresh per DATA-10 policy. Days that aired are kept, also of a show finished since; older ones, a year back, load 13 weeks at a time when they come into view, and a day that is not loaded never says it is empty (#435).
- AIR-05 [CORE] [done] Click on the card (title or body) opens the anime page; the poster plays when the episode is on disk (ring on it) and otherwise opens the anime; the split download button's main half does the obvious download action (best release, pause, resume, retry, start, or pick) and its chevron opens the small Releases popup below the button; an episode that has not aired and has no automatic-downloads switch to offer has no chevron and no "Releases"; right click opens the context menu with "Releases" (never "Find torrents" beside it); hover shows the preview (#110). Dragging starting on a button or poster still drags the strip.
- AIR-06 [LATER] [done] Notify when a list entry's new episode airs (local timer from cached schedule).

## LIST: anime list page (status pages)

- LIST-01 [CORE] [done] Status views via sidebar children with counts; rewatching entries appear under Watching; "all" list view. The "All" tab (sidebar, header tabs, Ctrl+Tab, palette) lists every entry grouped by list status unless another grouping is picked (#214).
- LIST-02 [CORE] [done] Table view: columns Title, Progress, Duration, Rewatches, Score, Average, Type, Season, Started, Completed, Last updated, Notes; header show/hide, reorder, resize, persisted; Reset to defaults (v1 header menu; Qt code-only); status icon column (v1).
- LIST-03 [CORE] [done] Sorting: header click, Sort menu (Title, Progress, Duration, Rewatches, Score, Average, Type, Season, Started, Completed, Last updated, Notes, Popularity), per-column default direction, persisted; v1 secondary sort. Part of the shared query model (#107) and toolbar (#111); group-by (status, type, season, year, airing) on every collection.
- LIST-04 [CORE] [done] Cards view (Qt-only): poster grid, progress overlay, summary "Type · N eps · Season · Score", genres/studios lines, 5-line synopsis; View menu List/Cards persisted. The shared card (#109) shows poster, status, progress and "Type · score"; completed anime carry your score as a badge on the cover's top-left instead, in your AniList score system, on every page with cards; episodes, season, genres, studios and the synopsis are in the hover preview (#110).
- LIST-05 [CORE] [done] Progress cell: painted bar watched/total; unknown total ratio 0.8.
- LIST-06 [CORE] [done] Hover quick actions in progress cell (-1/+1 episode, score dropdown); Ctrl+=/Ctrl+- and numpad increment/decrement. Audit: numpad keys: #95.
- LIST-07 [CORE] [done] Inline score editing using AniList score system (POINT_100/10_DECIMAL/10/5/3) — a menu, with a field for the exact score on the 100 point and decimal systems; Ctrl+0..9 sets score in tens (stars or smileys on the 5 and 3 point systems). Smiley scores are drawn as coloured faces. The score system is read again with every list sync.
- LIST-08 [CORE] [done] Text filter on title/synonyms (romaji/english/native) bound to global search box; "No items found." empty state. Fuzzy, ranked by relevance while typing; "N of M match" in the toolbar (#111).
- LIST-09 [CORE] [done] Row interactions (Decisions 14, #104): click opens the anime page or toggles while anything is selected, Ctrl/Shift+click select, checkbox, right-click context menu (on the selection when the item is in it), Enter opens, arrows move the focus, Shift+arrows extend, Space toggles, Shift+F10 / menu key open the menu, Ctrl+A, Esc clears, Del removes, Ctrl+C copies titles, Ctrl+O opens folder; double and middle click do nothing.
- LIST-10 [CORE] [done] Persist list state (sort column/order, view mode, column layout) in session file.
- LIST-11 [LATER] [done] Progress bar extra segments: available-in-library, aired-estimated; missing-episodes/airing tooltips — needs library index.
- LIST-12 [LATER] [done] Highlight rows with the next episode in the library and a now-playing row icon. Anime List cards show a play button with the next episode number when it is on disk.
- LIST-13 [LATER] [done] Advanced filter syntax (`id: eps: title: genre: producer: tag: note: type: season: year: rewatch: duration: score:` with `= >= > <= <`); v1 only. Typed into the search box on any collection, translated into the query model (`seiton-core` `query.rs`, #107) and shown as removable pills (#111). On Browse only the terms a pill holds apply (they go to AniList); the rest (`score:`, `eps:`, `note:`, ...) are left out of the request and a note names them as ignored (#112). `score:` is your own list score on your score scale; AniList's average score is the Avg score pill.
- LIST-14 [LATER] [open] Group view while typing (per-status groups plus "Not in list" remote results) — Browse covers this.
- LIST-15 [SKIP] Configurable double-click / middle-click actions (nothing, edit, open folder, play next, info, page) — replaced by one set of click rules (Decisions 14, #104).
- LIST-16 [LATER] [done] Export list as Markdown (`animelist_<epoch>.md`, per-status headings) with folder picker and status message.
- LIST-17 [LATER] [done] List tooltips (Title, Season dates, Last updated absolute, Notes) — polish.
- LIST-18 [SKIP] Export as MyAnimeList XML (`update_on_import`) — MAL format; AniList-only.
- LIST-19 [SKIP] Per-status filter dropdown duplicates for Kitsu partial library — Kitsu-only.

## MEDIA: anime context menu and anime page

- MEDIA-01 [CORE] [done] Context menu core: Play episode N (only when downloaded), Mark episode N watched (when listed and below total), Status submenu (5 statuses with check, or Watching/Planning when unlisted), Score submenu (listed only), Find torrents (not when complete or unreleased), Open folder (when known), Open on AniList, Remove (when listed); "This is what's playing" when media is unrecognized. Watch trailer, Torrent preferences and Search on live in the anime page's More menu only. Separators sit only between non-empty sections. Refreshing the anime is F5 on its page (#215).
- MEDIA-02 [CORE] [done] Add to list submenu (Watching, Planning; change the status after adding) for not-in-list anime (with several selected and none on the list, Add to list offers every status, #303); list-status change for entries.
- MEDIA-03 [CORE] [done] Edit... (single) opens the anime page; Remove (Del, menu, batch menu) for one entry or the whole selection: up to ten at once with Undo, more after a confirmation listing the titles (#95).
- MEDIA-04 [CORE] [done] Set as now playing... (manual match of unidentified playing media; adds detected title as user synonym) — see MATCH-11.
- MEDIA-05 [LATER] [done] External search links: AniDB, Anime News Network, Reddit episode discussion, Wikipedia, YouTube (trailer id else search) — convenience.
- MEDIA-06 [LATER] [done] Batch Edit submenu: date started (clear/set to airing start/pick a date), date completed (clear/airing end/last updated/pick a date), Episode..., Notes..., Score, Status — multi-select power feature.
- MEDIA-07 [LATER] [done] Multi-selection Copy Titles/Links (and Ctrl+C), Clear selection.
- MEDIA-08 [SKIP] Kitsu and MyAnimeList entries in External/Search menus; MAL/Kitsu web-links menus.
- MEDIA-09 [CORE] [done] Anime page information: eyebrow (format, season, episodes, score), Details (airing status, duration, dates, studios, popularity, producers, synonyms, official site and streaming links only), clickable genre and tag chips opening Browse filtered to that genre/tag over all seasons, HTML synopsis (long ones collapsed with Show more), trailer link in More menu, poster click opens AniList, alternative titles header, hero Play button only when next episode is on disk.
- MEDIA-10 [CORE] [done] Anime page list entry (only if in list, else Watching / Planning add buttons): episodes watched (max=count; a slider when the count is known, saved on release), times rewatched, status, score (AniList format), start/finish dates (date pickers), rewatching, notes; rewatch toggle resets progress, Completed auto-fills progress.
- MEDIA-11 [CORE] [done] Anime page recognition settings ("Title & files"): display title override, recognition synonyms, library folder — auto-saves on change/blur/Enter with no Save button.
- MEDIA-12 [CORE] [done] Anime page (issue #2, replaces the details windows): a page of the main window in the back/forward history (Esc / Alt+Left return), banner (blurred cover fallback), F5 refresh, refetch on open when not refreshed in the last 5 minutes, cached data offline. Episodes (#144) are one grid of episode cards (`seiton_ui::episode`), 15 per page in 3 or 5 columns, opening on the page with the next episode and staying there after an edit. A card shows its 16:9 picture (AniZip still #145, mpv thumbnail #147, else a blurred slice of the banner spread over the row), the number badge (✓ when watched), UP NEXT, a progress bar (watched, resume position #146, or download progress), two title lines and the air date or countdown with the sync state icon and, under the pointer, the action ring (clicking the card does it) and, when not on disk or a disconnected drive, a corner button that opens the small Releases popup. Click plays (resumes) the file, runs the download action when aired without a file (opening the small Releases popup if no sure match is found), or shakes when not aired or on a disconnected drive; right click offers Resume at / Play from the start, Mark watched up to N, Mark unwatched from N, Releases, Open folder and (when on disk) Delete file… (moves to Trash / Recycle Bin after confirmation); Find torrents stays on the anime page itself and via the search icon inside Releases. Up to 8 pages: range chips with the share watched and a dot for pages with downloads; more: a minimap (one segment per page: watched, files, to download, not aired, current), the arrow pager, Go to episode (jumps and flashes the card) and Go to next episode. Left and Right arrow keys flip pages like on the Schedule; page changes glide one page width with the Schedule's spring.
- MEDIA-15 [CORE] [done] Resume where you stopped (#146): the position of a playing single-episode file is saved locally (every 10 s of playback, on pause and close; not in the first minute; forgotten once the episode counts as watched) and playing an unwatched episode starts 5 s before it, unless the file changed size. Settings > Playback > mpv > "Resume episodes where I stopped" (on; off forgets every position).
- MEDIA-16 [LATER] [done] Episode pictures (#145, #147): AniZip stills downloaded once and never revalidated, in their own small memory cache (8 MB, at least one page); "Blur until watched" hides unwatched ones. Opt-in frames from the user's own files made by mpv (one frame at 22%, two at a time, cached per file version with the downloaded images, failures remembered). Settings > Appearance > Episodes.
- MEDIA-13 [LATER] [done] Torrent-search title override and "use first alternative title to search torrents"; fansub group preference (v1) — tied to TOR. #438: the star on a release saves its group, quality and kind for the show.
- MEDIA-14 [SKIP] Separate v1 "Anime Information" popup vs Now Playing modes — Qt MediaDialog unifies.

## SRCH: searching AniList on Browse

- SRCH-01 [CORE] [done] Remote AniList search over all seasons on Browse (Decisions 15): text + filters Type (TV, OVA, Movie, Special, ONA, Music), Status (Airing, Finished, Not yet aired), List status and On disk (local filters). Typing searches after half a second from three characters on, Enter at once; a filter change searches again; paginated accumulation ("Load more"). A search answered in the last day comes from the cache, F5 asks AniList again. The query model (#107) is translated to AniList variables (#112).
- SRCH-02 [CORE] [done] Sort (Title, Duration, Average, Type, Season, Popularity, Episodes; Relevance while there is text, then the sort from before again), view Cards/Table/Details (default Cards), sort, grouping and view persisted (default Popularity, no grouping), filters not; Esc on an open filter menu closes it and keeps its picks; the pill's x clears the filter (#238).
- SRCH-03 [CORE] [done] Results carry list state (in list/not) and support full context menu; "No results found" empty state.
- SRCH-04 [LATER] [done] Additional AniList filters: genres (several), tags, minimum average score (SEA `ListAnime`), as pills on the collection toolbar (#111).
- SRCH-05 [LATER] [done] Ctrl+Enter local-only title search (v1) — LIST-08 filter suffices.
- SRCH-06 [CORE] [done] Offline search: show cached results for previously run queries; otherwise filter local list and cached metadata with an "offline" notice.

## SEAS: seasons on Browse (v1)

- SEAS-01 [CORE] [done] Season definitions with AniList shifted seasons (Winter = Dec-Feb), date ranges, prev/next, unknown sorts as future.
- SEAS-02 [LATER] [done] Season selector on Browse (All seasons, the default; latest 2, per-year to 2010, decades), prev/next while a season is picked, Refresh data. A season is filtered and sorted locally (#113).
- SEAS-03 [LATER] [done] Group by (Airing status/List status/Type and the other collection groupings), Sort by (Airing date/Episodes/Popularity/Score/Title), View (Cards/Details/Table) persisted (#113).
- SEAS-04 [LATER] [done] Season hover preview (#110), context menu, empty-state texts; middle click does nothing (Decisions 14).
- SEAS-05 [LATER] [done] Season review: drop NSFW, out-of-range start dates, add list items in range; refresh if >20 items lack data. Pure logic in `seiton-core` (`season_review.rs`), applied to Browse's season (#113).
- SEAS-06 [SKIP] v1 in-memory SeasonDatabase file/format and MAL season endpoint — AniList season query replaces.

## HIST: history and sync queue

- HIST-01 [CORE] [done] History page: "Queued for update" plus "History" groups; columns Title, Details (episode/score/status/dates/add/remove), Last modified; details on double-click; sidebar counter = queue length. #202: the log leads with the date and merges unbroken episode runs of one anime in a period into one line ("Episodes 24-26"); removing that line removes its entries.
- HIST-02 [CORE] [done] History log row added on every saved episode change; Remove entry (confirm); Clear history; Clear queue (confirm, warns unsynced changes lost).
- HIST-03 [LATER] [done] Clear queue "Merge" option (apply queue locally without sync); edits blocked while update in progress (v1).
- HIST-04 [LATER] [done] History size cap setting (`history.limit`) — retention tuning.

## STAT: statistics (v1 only)

- STAT-01 [LATER] [done] Statistics page: anime count, episodes watched (incl. rewatches), time spent, time to complete (planned), mean score, deviation.
- STAT-02 [LATER] [done] Score distribution bar chart (10 bars, format-aware labels).
- STAT-03 [SKIP] Local database stats on Statistics — removed; the cache size and Clear cache live in Settings > Network & Storage (SET-CAC-01).
- STAT-04 [SKIP] Taiga connection counters, uptime, "Tigers harmed" — joke/noise.
- STAT-05 [LATER] [done] Dashboard breakdowns: list by status, genres, formats, studios and release years, mean score against AniList's for the same anime; status, genre, format and year marks open the Anime List filtered to them.

## LIBR: library folders, scanning, playing files

- LIBR-01 [CORE] [done] Multiple library folders: add (picker) / remove / dedupe, case-insensitive prefix check, tolerate missing (unmounted) folders. #202: one folder shows as a slim line with its menu; "All folders" appears from two folders; Add folder lives in the header only.
- LIBR-02 [CORE] [done] Recursive video discovery (`walkdir`): extension list, skip `._*`, follow symlinks with visited set, skip hidden, min file size (default 10 MiB).
- LIBR-03 [CORE] [done] On-demand `findEpisode` / `findFolder` via matcher (Qt scanner); per-anime folder assigned when identified/played, cleared when missing.
- LIBR-04 [CORE] [done] Play next episode (watched+1, wraps to 1 when complete; the context menu's "Play", shown only when that episode is downloaded, #303) by launching mpv with `--input-ipc-server` (DET-17); "Could not find episode" message; open folder (`explorer`/`xdg-open`/`open`).
- LIBR-05 [LATER] [done] Persistent available-episodes index (per-anime bitmap, next-episode path cache), scan menu, startup scan, periodic 30 min rescan.
- LIBR-06 [LATER] [done] Random anime (list, next available, not completed/dropped; Ctrl+R) and next of last watched (Ctrl+Shift+R), both in the command palette, Settings > Shortcuts and the macOS Anime menu. The context menu's Play submenu (last episode, random episode, episode picker, Start new rewatch) was removed in #303: episodes are picked on the anime page's Episodes grid.
- LIBR-07 [LATER] [done] Folder watching for library changes (v1 `ReadDirectoryChangesW`) -> repl: `notify` crate with debounce; assign/clear folders, update index.
- LIBR-08 [LATER] [done] Library page (Qt): location combo, file tree with Anime/Episode columns, rename (F2), delete to trash, refuse executables, Details — Library folders + list cover MVP.
- LIBR-09 [CORE] [done] Launch mpv from configured path with extra args instead of OS default (`recognition/mediaplayers/launchpath` in Taiga) — see SET-MPV-01.
- LIBR-10 [LATER] [done] Folder name -> anime assignment on scan (`OnDirectory` identifies dirs without episode checks) — needs persistent scan.
- LIBR-11 [SKIP] Win32 `FindFirstFile` search and `FileSearch` class — walkdir replaces.

## NP: now playing and list-update session

- NP-01 [CORE] [done] Now Playing bar and page: compact bottom bar showing title and episode while playing, "Updated to episode N" with Undo after committing (until 30 seconds after the player closes), or skip-ahead (from the update percent) / unrecognized actions; clicking opens the Now Playing page; hidden when idle. The Now Playing page has one axis, the same in every state: the anime's name (shared click rules and hover preview, #109, #110; two lines before it gets smaller), "Episode 9" with its title, the episodes as a carousel, a bar and one row of buttons, on the blurred picture of the episode in the middle. The carousel has the episode it is about in the middle, its neighbours smaller and fading out at both sides; the number stands on the picture, with bars on the one that plays and a check on a watched one. The bar is the progress of what is in the middle: playback (click/drag to seek, with a small coloured mark at the update percent when the episode will be marked by itself), "Starts in 7", or "Downloading" with its percent; with nothing under way it keeps its place, empty. In the row stand previous episode, back 10 s, a round button, forward 10 s, next episode (mpv IPC; only while mpv plays, previous/next only when in the library). The watched button (NP-05) and Close stand at the top right. The round button is pause/play while mpv is open, else it plays the episode in the middle, downloads it as on the anime page when it is not in the library (in greys, "Not in library"), or stops its download. Unrecognized media (NP-12) has the possible anime as its cards, with "This is it" and a search in place of the watched button. Dragging, the arrow keys, a wheel or touchpad and a click on a card beside the middle move the carousel, which always rests on an episode; while mpv plays, one that was moved to the middle has a ring that plays (or downloads) it, and the episode that plays goes on in the bottom bar's own form at the foot of the page, which leads back to it. It goes back only when the page is opened again or the episode changes. After an episode that was watched up to the update point (or updated in the list; also one watched before, or with the mark taken back or updating off) the page stays until the user goes elsewhere, also when it was the last one. In every other case it closes with mpv, unless a question or Undo is open. When the episode ends, or mpv is closed past that point (`end-file` with reason `eof` or `quit`, or `eof-reached` with `keep-open`), the carousel glides on to the next one, which starts after 10 seconds when its file is there. Close stops watching: mpv closes, or the countdown stops; with neither, it leaves the page. That countdown runs only while the page is shown in the active window (which may take 3 seconds to become active after mpv) and the next file exists; moving the carousel, leaving the page or the window, Undo, opening search or a menu, a "skips ahead" question or another file end it for good, and mpv crashing never starts it.
- NP-02 [CORE] [done] Update session state machine: Idle, Denied, Watching (percent), Confirming (skip-ahead), Committed, Cancelled; resets per new media.
- NP-03 [CORE] [done] Update decision: Deny (outside library, invalid episode, already watched), Confirm (skips ahead), else Allow; status texts per reason. Decided again when the list changes during playback (Rewatch, an edit, a sync), and an update never takes progress back outside a rewatch (#431).
- NP-04 [CORE] [done] Trigger: percent watched (NP-09) only.
- NP-05 [CORE] [done] One watched button on the Now Playing page: "Mark watched" while the episode plays, "Watched" with Undo once it is marked ("Episode 9 watched" when it is over, "Completed" after the last one), "Mark 9–11 watched" for a skip-ahead, which waits for a click. Undo takes the mark back, and that file is not marked by itself again; the button marks it by hand, also after the player closed. It shows only while there is something to mark or to take back; one that is not on the list is added by the button. The bar has Undo after an automatic update and the skip-ahead question.
- NP-06 [CORE] [done] Entry mutation on commit: watched=n, start date at ep 1, completion date at last ep, rewatch finish increments count, status Completed/Watching; StartWatching adds absent anime and fetches metadata.
- NP-07 [CORE] [done] Confirm-required update (skip-ahead) raises notification when window inactive (Qt "Confirm list update").
- NP-08 [SKIP] Pause countdown while mpv is paused — removed with the delay countdown.
- NP-09 [CORE] [done] Percent-watched trigger from mpv `time-pos`/`duration`; configurable threshold, default 85% (Seanime uses 80%; strict `>`; first tick after a file change never fires); commits automatically with Undo.
- NP-10 [SKIP] "Ask for confirmation" mode with keep-status / change-status choices and "don't ask again" — removed in favour of automatic updates with Undo.
- NP-11 [CORE] [done] Home dashboard: Continue Watching (up to 20), watched last week, Recently Started / Finished, Upcoming airing (from cached schedule, AIR-*); "new episodes in library" once LIBR-05 exists. Renders offline from cache. The shelf and Recently completed use the shared card and row (#109); the hero poster opens the anime page (#104). Airing soon (next episode per Watching/Planning anime in the coming week, from the cached schedule) and Recently started (start date in the last 30 days) are compact row sections (#97).
- NP-12 [LATER] [done] Unrecognized-media candidate picker with scores and "Not in the list? Search for more" (v1 Now Playing page).
- NP-13 [LATER] [done] Recognition notifications: notify on recognized/not recognized, with a fixed text (Decisions 23).
- NP-14 [CORE] [done] Tray badge and tooltip reflect playing state — tray is CORE (SHELL-07).
- NP-15 [SKIP] Seanime AutoPlayNext player-queue append and manual streaming tracking — SEA torrent-streaming features, out of scope.
- NP-16 [LATER] [test builds] Built-in player (#397, Cargo feature `builtin-player`): libmpv in the card of the Now Playing page. F or a double click makes it full screen, window included; Esc puts it back in its card, and Esc again leaves the page with the player going on in the bar. The controls and the pointer go after 2.5 seconds without a movement. Subtitles are drawn at the size on screen, whatever the video's own size. "Skip opening" and "Skip ending" stand above the bar in full screen and need chapters in the file, as does shrinking at the ending; a file without any chapters has "Skip 85 s" in its first five minutes. Space and F also work from the other pages while it plays in the bottom bar. Playing another episode ends the one that plays at once, and deleting the file that plays closes the player.
- NP-17 [LATER] [test builds] Play while downloading (#398, Cargo feature `stream-playback`, only with the built-in torrent client): the play button of an episode that downloads, with the progress as a ring around it and pause in its corner, and "Play episode N" or Play in the right-click menu for one that is not there yet, which picks a release first. With "Preload next episode" (off by default, #415) the first half of the next one comes while the one before it plays, past its middle and with enough buffered. It is a download like any other on the Torrents page and on its episode: under "Downloading", then "Paused" at half. Playing or resuming it fetches the rest and keeps it; one that is not touched is removed after a day. A paused torrent goes on when the player that shows it runs out. A download of the built-in client stops with "Disk full" when less than 512 MiB would be left on the disk.

## DET: media detection

- DET-01 [CORE] [done] MPV connection manager: Windows named pipe / Unix socket JSON IPC client, poll for pipe every 3 s (every 100 ms in the first 15 s after Seiton started an mpv), reconnect on close, enable toggle (off ends the running session without an update, on recognizes the file that is open, #431), reset on no media. A changed IPC name applies at once, without a restart (#239).
- DET-02 [SKIP] Linux MPRIS over D-Bus and `/proc/<pid>/fd` scan — MPV only by decision.
- DET-03 [SKIP] Windows window/handle enumeration with `players.anisthesia`, UI Automation — MPV only by decision.
- DET-04 [SKIP] macOS backend (AppleScript/MediaRemote/`lsof`) — MPV only by decision (macOS mpv IPC works via DET-01 later).
- DET-05 [CORE] [done] Media-info extraction from mpv `path` (full file path) and `media-title` fallback; parse file name then parent dirs; discard non-video.
- DET-06 [CORE] [done] Title validation: video extension required, audio extensions rejected, OP/ED/PV/preview types rejected, library-only check.
- DET-07 [SKIP] Player list (43 players in `players.anisthesia`, per-player enable, Default vs browser type) — MPV only by decision.
- DET-08 [SKIP] Streaming detection (browsers, junk-title cleanup, provider regex table) — skipped entirely by decision.
- DET-09 [SKIP] Streaming providers to ship (YouTube, Plex, Jellyfin, ...) — streaming skipped by decision.
- DET-10 [SKIP] Add current streaming services (Crunchyroll, HIDIVE, Netflix) — streaming skipped by decision.
- DET-11 [SKIP] Defunct providers AnimeLab, Funimation, VRV, Wakanim, Veoh, Yahoo View — streaming skipped.
- DET-12 [SKIP] User override of players/providers data file — no player list exists.
- DET-13 [CORE] [done] mpv playback state via `observe_property`: `path`, `media-title`, `time-pos`, `duration`, `pause`, `eof-reached`; feeds NP-09 and the Now Playing page.
- DET-14 [SKIP] Player focus detection — replaced by mpv pause state (NP-08).
- DET-15 [SKIP] Windows-only player entries (window classes, Windows Media Player, Winamp) — no player list.
- DET-16 [SKIP] v1 Anitomy-specific ignored-strings and delimiter options — habari has no such options.
- DET-17 [CORE] [done] Seiton launches mpv itself with `--input-ipc-server=<pipe/socket>` when playing library files (LIBR-04), so detection is guaranteed for Seiton-started playback. While an mpv is connected the file opens in that one (`loadfile`, with its resume position), so Seiton always follows what it started (#431).
- DET-18 [CORE] [done] Externally started mpv: user sets `input-ipc-server` in `mpv.conf`; Seiton offers to add it (locate mpv config dir, back up, append line, show result).
- DET-19 [SKIP] Other player backends (VLC HTTP, MPC-HC HTTP, IINA, MPRIS players) — MPV only by decision.

## MATCH: recognition, parsing, scanner matcher, hydrator (Seanime replaces Taiga)

- MATCH-01 [CORE] [done] Habari parser port: tokenizer (full-width normalize, char classes, kinds), keyword tables, season/episode/title/release-group/formatted-title stages, cleanNumber, fixpoint instead of `goto`.
- MATCH-02 [CORE] [done] Habari golden tests: 218 `data.json` cases plus parser/tokenizer unit tables (skip `failing.json`).
- MATCH-03 [CORE] [done] LocalFile parse: strip library prefix, filename + folder-below-root parse, ParsedData uses FormattedTitle, season/episode/part singles vs ranges.
- MATCH-04 [CORE] [done] Title variations: file/folder titles, season and part expansions (Season N, SN, 2nd Season, Part, Cour, Roman), folder-title combos, ignored folder names, parent-folder titles with -2.0 penalty.
- MATCH-05 [CORE] [done] Candidate media set: user's AniList collection plus one-hop relations (PREQUEL/SEQUEL/SPIN_OFF/ALTERNATIVE/PARENT; TV/MOVIE/OVA/SPECIAL); NormalizedMedia helpers (titles, current episode count = nextAiring-1).
- MATCH-06 [CORE] [done] MediaContainer: normalized-title cache, token index (with short adjacent-token joins), Latin-only synonym filter; `NormalizeTitle` (season/part/year/clean base/denoised).
- MATCH-07 [CORE] [done] Matcher scoring: title compare (exact 15, normalized 14, token, Dice), season/part/year/format scores, threshold 6.0, deterministic tie-break by collection order then id; byte-length parity. A wrong year tag no longer vetoes a near-exact title (#73).
- MATCH-08 [CORE] [done] Helper library: ExtractSeasonNumber/PartNumber/Year, ValueContains{Season,Special,NC,Batch,IgnoredKeywords}, ExtractNCType, resolution normalize, EfficientDice, `strsim`.
- MATCH-09 [CORE] [done] File format type detection (NC, OVA, Special, Movie, Extras/Specials folder) feeding format score.
- MATCH-10 [CORE] [done] Hydrator: episode/AniDB-episode assignment for main, NC (OP/ED), special (S-numbering), movie, unnumbered, episode 0 (progress = Episode+1), batch ranges (a "01-02" file is a main file for every episode it holds: each one plays, counts as on disk and is marked watched, #430). An episode whose airing time has passed counts as aired, also before the list is read again. The files of an entry that is itself an OVA, ONA or special are its main episodes.
- MATCH-11 [CORE] [done] Manual match/unmatch on unrecognized files and playing media; user synonyms saved (highest priority, non-main titles), display-title override, service synonyms. "Match..." in Library > Files (inspector and right-click menu) and Library > Not recognized says which anime and episode a file is (#241): the matcher's best guesses, a search over the list and the anime saved on this computer (works offline), and an episode field. The match is locked, so scans, restarts and renames keep it (a rename outside Seiton is followed by the file's size and modified time); Unmatch hands the file back to the matcher.
- MATCH-12 [CORE] [done] Now-playing matching: a file the library recognized plays as the anime and episode stored with it, by a scan, a rule or by hand (#241, #430); an ignored file updates nothing. For every other file habari + matcher run against the collection on the detected file/title (no prior scan needed). Picking the anime in Now Playing also matches the library file, locked like "Match...". Files are matched again when anime, titles or synonyms on the list change (locked and ignored ones stay as they are); quick changes end in one scan.
- MATCH-13 [CORE] [done] Episode validation vs episode count: unknown count passes; batch/no-episode rules; number 0 handling; AniList airing count used for currently-airing shows.
- MATCH-14 [CORE] [done] Absolute -> relative episode numbering via media tree (prequel/sequel walk) and mapping data from the MappingProvider (MATCH-23; offset = first absolute number - 1, part-relative normalization), cached offline (DATA-11). An unknown absolute number (0) gives no range and falls back to air-date order (#245). Without mapping: prequel-chain sums, else special `S{diff}`.
- MATCH-15 [SKIP] Taiga anime-relations.txt redirection — outdated; MappingProvider replaces.
- MATCH-16 [LATER] [done] Lock / ignore / unmatch actions, persistent LocalFile store, scan summary and progress events, shelving of unmounted drives.
- MATCH-17 [LATER] [done] Config regex matching rules (path -> media id) and hydration rules (episode calc expressions) — power-user overrides.
- MATCH-18 [LATER] [done] Auto-scanner: watcher-triggered rescan with debounce, skip locked/ignored — needs persistent scan.
- MATCH-19 [CORE] [done] Discrepancy handling (AniList vs AniDB main count: AniDBHasMore, AniListCountsEpisodeZero, specials) — pairs with MATCH-14, uses mapping data.
- MATCH-20 [SKIP] Taiga Anitomy-based recognition (v1 trigram/Jaro-Winkler score, v2 exact normalized lookup, ExtendAnimeTitle) — Seanime matcher replaces.
- MATCH-21 [SKIP] Seanime enhanced scan (MAL search, offline DB), legacy Levenshtein/Jaccard matcher, plugin hooks.
- MATCH-22 [SKIP] Auto-adding unmatched media to AniList Planning after scan — surprising list mutation.
- MATCH-23 [CORE] [done] `MappingProvider` trait (AniList id -> episodes map, AniDB ids, offsets, special counts); default AniZip (`https://api.ani.zip`) with configurable base URL; responses cached offline; see Decisions 12.

## SYNC: AniList service and sync engine

- SYNC-01 [CORE] [done] AniList GraphQL client: Viewer, Media, MediaListCollection (full list), MediaSearch (Page, season/year/format/status/sort), SaveMediaListEntry (dirty fields only), DeleteMediaListEntry (404 = success).
- SYNC-02 [CORE] [done] Auth: Seiton's own AniList client (id 56356); login by local loopback redirect (preferred; authorization code grant when the build carries the client secret, implicit grant otherwise) or token paste; token in OS keyring; Viewer name and score format read; expiry asks re-authorize; the loopback callback checks a random OAuth state (#56). Logging in as a different account than the one the local list belongs to forgets the old entry ids and pulls the new list before pushing; edits still queued for the previous account are never sent with the new token: the user discards them or cancels and logs in as the previous account (#243).
- SYNC-03 [CORE] [done] Offline-first dirty-field queue (persisted in SQLite, survives restarts): per-anime bitmask, merged pushes, 10 s settle, 5 min retry, oldest first, add/update/delete, reconcile with in-flight edits, retry count/last error; auto-drains when online (DATA-09).
- SYNC-04 [CORE] [done] Synchronize: push queue before pull; pull whole list only when queue empty; prune server-missing entries not queued; public-list read by username when logged out (not when the login expired, #429); an edit AniList rejects for good is marked stuck and does not block pulls (#55). After an account switch the new account's list is pulled before anything is pushed (#243). An anime added here that AniList already has further along keeps AniList's entry. With automatic sync on the list is also read after a reconnect, and when the window becomes active more than an hour after the last read. Entries hidden from the status lists are read from the custom lists (#429).
- SYNC-05 [CORE] [done] Status/enum mapping (CURRENT/REPEATING, PLANNING, PAUSED...; formats, media status), 0-100 internal score, fuzzy dates, HTML description strip, main-studio split, non-JP native title as synonym.
- SYNC-06 [CORE] [done] Metadata staleness and refetch per DATA-10 TTL policy (1 week finished / 1 hour otherwise); 404 invalidates anime unless queued; never refetch while offline.
- SYNC-07 [CORE] [done] HTTP layer (reqwest): User-Agent, timeouts, proxy (HTTP/SOCKS5), Cloudflare/DDoS-guard error text, GraphQL error and validation message rewriting.
- SYNC-08 [CORE] [done] Client-side rate limiting and 429 backoff (Taiga has none; SEA uses 5 req/10 s) — required for AniList.
- SYNC-09 [CORE] [done] Auto-sync toggle (`sync.enabled`), sync at startup, "queued for update" when unauthenticated.
- SYNC-10 [CORE] [done] Airing schedule queries (AiringSchedule: upcoming/recent for list entries and all airing anime) for AIR-*, dashboard and estimates; cached (DATA-11).
- SYNC-11 [LATER] [done] Failed-update notification with click-to-retry (v1 "Update failed" balloon).
- SYNC-12 [LATER] [done] Adult-content handling: isAdult flag, NSFW hide/show setting, which every search follows.
- SYNC-13 [SKIP] MyAnimeList service: OAuth2 PKCE, REST v2, client id, rating names, `Authorize...`, PIN dialogs, upcoming link, not-approved balloon.
- SYNC-14 [SKIP] Kitsu service: password grant, JSON:API, rating systems, partial library, "Categories" label, profile URL.
- SYNC-15 [SKIP] Multi-service switching (confirm, clear local DB, queue-empty check) and per-service id maps — single service.

## DATA: storage, cache, model

- DATA-01 [CORE] [done] SQLite (`rusqlite`) store: anime cache, list entries, per-anime settings (display title, folder, synonyms), history, queue; version meta; in-memory maps; change signals.
- DATA-02 [CORE] [done] Model: Anime details, list entry, enums (Status, Type, AgeRating, list Status), FuzzyDate with partial parts, kMaxEpisodeCount 1900, unknown count -1.
- DATA-03 [CORE] [done] Derived helpers: airing status (JST), estimate episode count/length/last aired, isNsfw, preferredTitle (romaji/english/native fallbacks), progress ratio.
- DATA-04 [CORE] [done] Image cache: disk + memory, async load, `If-Modified-Since` revalidation (skipped offline), retry cooldown, 404 clears URL; AniList `coverImage.extraLarge`.
- DATA-05 [CORE] [done] Config files: settings, accounts (tokens to keyring), session (UI state) as JSON; per-OS data dir (`dirs` crate).
- DATA-06 [LATER] [done] Portable mode (data next to exe) — packaging option.
- DATA-07 [CORE] [done] Cache management: the total size and one Clear cache for images, metadata, search, schedule, mapping and the torrent searches. It never touches the queue, History, stored `.torrent` files, or the metadata of anime on the list, in History, in the queue or with files on disk (Decisions 23).
- DATA-08 [SKIP] v1 XML databases (`anime.xml`, `history.xml`, per-user folders) and `.new` write-swap — SQLite/JSON replace.
- DATA-09 [CORE] [done] Offline mode: detect connectivity (request failures + OS hint), banner/status chip, every page renders from cache, queued edits survive restarts, sync resumes automatically on reconnect. Offline-first is a core principle. The OS network-change hint triggers the probe (#96).
- DATA-10 [CORE] [done] Cache TTL / refresh policy: fixed per-kind TTLs (metadata 1 h airing / 7 d finished, schedule 1 h, search 1 d, mapping 6 h airing / 7 d finished, images 7 d), stale-while-revalidate, manual refresh (F5), never evict while offline.
- DATA-11 [CORE] [done] Persistent caches beyond metadata/list/images: search results, airing schedule, mapping data (SQLite).

## TOR: torrents and RSS (v1 only; Qt stub)

All LATER but important. Complete spec: docs/specs/TORRENTS.md.

- TOR-01 [LATER] [done] Fetching + RSS 2.0 parse (namespace elements) of a search, per-source extraction (size, seeders, magnet, info link) for Nyaa.si, NekoBT (#452), AnimeTosho (its JSON API), SubsPlease, TokyoTosho, AniDex. Checked against the live sites (#5).
- TOR-02 [LATER] [done] Which anime and episode a release is: habari parse and matcher. Taiga's examine pipeline for a feed went in #438.
- TOR-03 [LATER] [done] Removed in #438: Taiga's filter engine. The Schedule says what downloads (TOR-06), Groups, Quality and Never say which release; the update reads the old filters once (spec 8.11.4).
- TOR-04 [LATER] [done] Removed in #438 with TOR-03: filter presets, editor and quick filters.
- TOR-05 [LATER] [done] Torrents page: Seiton's own torrents in one table, grouped as Failed, On hold, Downloading, Seeding, Paused and Finished; progress, speed, time left, size and seeders; pause, resume, stop seeding, retry, open folder and remove (with or without the files) per row, group or selection; the title opens the torrent's page (#438, spec 9). The feed, filters and archive tabs are gone.
- TOR-06 [LATER] [done] Automatic downloads (#438, spec 8.11): the episodes on the Schedule's My list download when they are out, at the air time, by group, quality and words to avoid (Settings > Torrents, or the show's own). A click on an aired episode without a file downloads the same release; the releases of an episode can be picked by hand. No batches, except for a show released all at once; a double episode ("01-02") counts as both. A film is looked for after 12 hours, then ever less often (every 30 days at last) for up to a year, an episode for a week. A release whose name says another season never downloads by itself. A download goes to the anime's folder, or to where the library finds its files when that folder was moved, and waits while its drive is disconnected; episodes on that drive count as downloaded. It replaces the feed check, its notification and the filter-driven downloads of #165.
- TOR-07 [LATER] [done] Download: queued, magnet-or-.torrent validation, save path. #285: one queue that starts right away or on Start (held downloads, automatic ones too); a closed API client is waited for, not a failure, and can be started from Seiton (spec 14.7).
- TOR-08 [LATER] [done] Client launch with per-anime save path (aria2, Deluge, PicoTorrent, qBittorrent, Transmission, uTorrent) -> repl: `Command`, `xdg-open`/`open`, or SEA-style qBittorrent/Transmission API. Checked against real clients (#6); .bat/.cmd magnets escaped (#53).
- TOR-09 [LATER] [done] Per-anime torrent search (search URL with `%title%`), smart queries with every way a name writes the season and the number, in the syntax Nyaa, NekoBT and AnimeTosho each accept (#50). AnimeTosho and NekoBT are also searched by episode id (#460).
- TOR-10 [LATER] [done] Fansub group preference per anime (v1) and resolution filters; since #438 the star on a release, which also prefers its kind (codec and source), with Groups and Quality for every anime in Settings > Torrents. Quality is "Up to 1080p" until one is chosen: more than that only when there is nothing else. Releases of one group and quality say what differs ("HEVC", "NF", "v2").
- TOR-11 [SKIP] Defunct or dead feeds: nyaa.net, Pantsu, minglong, ShanaProject, acgnx, AnimeBytes title hack.
- TOR-12 [SKIP] SEA provider-extension runtime (goja), auto-select scoring profiles, torrent file analyzer — heavy; duplicates Taiga filters.
- TOR-13 [LATER] [done] Find the qBittorrent/Transmission executable (Windows App Paths and Program Files, `PATH`) to start the client when a download needs it (was SKIP; revised in #285 at the user's request, spec 15.1). The Windows default `.torrent` handler lookup stays dropped (OS `open`).
- TOR-14 [LATER] [done] Removed: the Seanime auto-downloader (rules, profiles, simulation, its queue and settings) went into the filters in #165, and those no longer decide what downloads since #438 (TOR-06). What the filters and rules said about groups, quality and words is carried over once, and a show they did not download starts with its downloads off (spec 8.11.4, 13.2).
- TOR-15 [LATER] [done] Format script language (`%vars%`, `$functions()`) reused for notification format (SET-ADV-02) and save-path templates; only kept if TOR needs it (see SHARE-03).
- TOR-16 [LATER] [done] Built-in BitTorrent client (librqbit, #361, spec 15.6), the default of a new install: downloads, resumes and seeds inside Seiton, video files only (#393), over the app's proxy, its own SOCKS5 proxy or none (#392). qBittorrent, Transmission and external apps stay as choices.

## SHARE: sharing / announce (v1 only)

- SHARE-01 [SKIP] Discord Rich Presence — skipped by decision.
- SHARE-02 [SKIP] HTTP announce (POST format string on start/update/stop) — skipped by decision.
- SHARE-03 [SKIP] Format script language (`%vars%`, `$functions()`) as used by announce — skipped; if torrent filters/notification format need it, see TOR-15 (LATER).
- SHARE-04 [SKIP] Sharing master toggle and per-provider enable — skipped by decision.
- SHARE-05 [SKIP] mIRC via DDE (`FindWindow`, channels, /me action, test connection) — Windows DDE, niche.
- SHARE-06 [SKIP] Twitter announce (keys and menu item only, no code path) — dead service.
- SHARE-07 [SKIP] Manual Announce submenu items and IRC colour-code helper menus — mIRC-only.

## SET: settings dialog pages (Zeron-styled settings)

- SET-GEN-01 [CORE] [done] Settings shell: page list with search, title, sections/cards (ZER `settings/widgets`), per-page reset to defaults; every value saves as it changes, text fields on Enter or blur with inline validation (Decisions 13); persisted in JSON.
- SET-ACC-01 [CORE] [done] Accounts: AniList login (loopback redirect or token paste, Seiton's client id), re-authorize, create-account link, score-format display.
- SET-ACC-02 [CORE] [done] Enable automatic synchronization; sync at startup.
- SET-ACC-03 [SKIP] Service selector plus Kitsu (email, username, password, tokens) and MAL (username, tokens) groups.
- SET-APP-01 [CORE] [done] Title language (Romaji default / English / Native).
- SET-APP-02 [LATER] [done] Appearance: theme presets, background and accent colours (picker + saturation), surface, backdrop, font — maps UI-16..19, UI-27.
- SET-APP-03 [SKIP] List actions: double-click and middle-click (nothing, edit, open folder, play next, info, page) — removed with the shared click rules (Decisions 14, #104).
- SET-APP-04 [SKIP] List appearance switches — removed (Decisions 23): the list always highlights an available next episode, and progress bars always show aired and library episodes (LIST-11, LIST-12).
- SET-APP-05 [CORE] [done] Tray: close-to-tray, minimize-to-tray, start minimized (SHELL-07/08).
- SET-APP-06 [SKIP] External links editor (`Name|URL`, `-` separator) — removed.
- SET-APP-07 [SKIP] Qt Style factory (`app.style`), "restart to apply" scheme note; MALgraph/Senpai/Monthly.moe default links.
- SET-LIB-01 [CORE] [done] Library folders list: add/remove, drag-and-drop hint.
- SET-LIB-02 [LATER] [done] Detect new files/folders under library (watch) — see LIBR-07.
- SET-REC-01 [CORE] [done] Enable media detection (mpv).
- SET-REC-02 [CORE] [done] Validation: ignore files outside library; ignore/confirm episode ahead of next.
- SET-REC-03 [CORE] [done] List update: percent-watched threshold (default 85%); automatic update with Undo (delay, wait-for-close, pause-while-paused and ask-confirmation removed).
- SET-REC-04 [LATER] [done] Behavior on recognized / not recognized: notify me.
- SET-REC-05 [SKIP] Media players checklist page — MPV only by decision.
- SET-REC-06 [SKIP] Streaming page (browsers, providers) — streaming skipped by decision.
- SET-SHARE-01 [SKIP] Discord and HTTP announce settings — sharing skipped by decision.
- SET-SHARE-02 [SKIP] mIRC page (service name, channels, /me, multiserver) and Twitter keys.
- SET-TOR-01 [LATER] [done] One Torrents page (#421): automatic downloads with Groups, Quality and Never (#438), Search on, Download to and the client; under Advanced: Start downloads, subfolders and custom search feeds. Below it a block named after the chosen client with everything that is only its own: connection, executable, start automatically, seeding, the built-in client's proxy (Same as Seiton, SOCKS5 or None; #392), and its rare options under its own Advanced (#437).
- SET-TOR-02 [LATER] [done] Downloads: Download to (a library folder, another folder or the client's default; an anime's own folder comes first), subfolder and its name template, client (built-in, qBittorrent, Transmission, external), Start downloads (Right away / Manually, #285).
- SET-TOR-03 [LATER] [done] Removed in #438: the filters list.
- SET-ADV-01 [CORE] [done] Proxy: type (HTTP/SOCKS5), host, port, username, password (masked). The password is kept in the OS keyring, not in settings.json; one written there by an older version moves to the keyring at the next start (#249). A saved proxy that cannot be used is skipped at startup (#429), except by the built-in torrent client: that needs SOCKS5 and does not run without it, unless it has its own proxy or none (SET-TOR-01, #392, spec 15.6).
- SET-ADV-02 [LATER] [done] Advanced list: library file-size threshold, use magnet links (external client only). The `.torrent` files folder (data folder) is fixed.
- SET-ADV-03 [SKIP] Advanced: certificate-revocation toggle, reuse connections, UI theme, ignored strings, parent-dir lookup, Kitsu partial library, Discord app id.
- SET-APP-08 [LATER] [done] Startup: autostart, check for updates (SHELL-09/12). The library is always scanned at startup (LIBR-05).
- SET-MPV-01 [CORE] [done] MPV group: mpv executable path, IPC pipe/socket name, extra args, "Add input-ipc-server to mpv.conf" action (DET-18).
- SET-MPV-02 [LATER] [done] Setup helper for mpv and, when it is the chosen client (#361), qBittorrent (#291): one dialog that finds both programs (PATH, the usual install places, an mpv zip unzipped in Downloads), says what is missing or why Seiton does not see them, and fixes what it can: points Settings at an installed copy, adds or corrects `input-ipc-server` in `mpv.conf` (backup first), turns on detection, turns on qBittorrent's Web UI for this computer only or skips its local login by editing `qBittorrent.ini` while qBittorrent is closed (backup first), matches the port, starts qBittorrent and tests the connection. Missing programs get the download page and, where Seiton knows one, the install command to copy (winget, apt/dnf/pacman/zypper, Flathub, brew). Opened from Settings > Playback > mpv and Settings > Torrents ("Check setup..."), the command palette, the toast when mpv does not start and the Torrents Downloads popover when qBittorrent does not answer. Nothing is installed by Seiton itself.
- SET-CAC-01 [CORE] [done] Settings > Network & Storage: one Clear cache with the total size (DATA-07); the lifetimes are fixed (DATA-10, Decisions 23).


---

## Decisions (product owner)

1. Player detection: MPV only, via JSON IPC (DET-01, 05, 13, 17, 18); other players and MPRIS/window enumeration SKIP; MPV settings group (SET-MPV-01).
2. Streaming-site detection: skipped entirely.
3. Percent-watched trigger CORE (default 85%), automatic list update with Undo (NP-09); delay countdown, wait-for-close, pause-while-paused and ask-before-updating removed (skip-ahead confirmation stays via `episode_ahead`).
4. Offline-first is a core principle: caches, offline queue, offline banner, TTL policy (DATA-04/07/09/10/11, SYNC-03).
5. Home dashboard and a dedicated airing schedule page (AIR-*) CORE; SYNC-10 CORE.
6. Episode mapping (MATCH-14/19/23) CORE via external provider, cached offline; anime-relations.txt SKIP (outdated).
7. Torrents stay LATER but are important (spec: docs/specs/TORRENTS.md); auto-downloader TOR-14 LATER (merged into filters in #165, replaced by the Schedule in #438); SEA extension runtime SKIP.
8. Discord RPC, HTTP announce and the announce-only format language: SKIP (SHARE-*); the language survives only as TOR-15 (LATER) if torrents need it.
9. Tray icon, close/minimize-to-tray, start minimized CORE (SHELL-07/08).
10. MVP platform Windows; no Windows-only APIs outside platform modules (SHELL-24); Linux opaque window accepted; macOS later.
11. AniList: Seiton's registered client (id 56356, secret injected at build time); loopback redirect login preferred, token paste fallback (SYNC-02).

12. Mapping provider (decided): AniZip. Seanime uses its own private undocumented server (URL base64-obscured in constants) and falls back to public AniZip (`https://api.ani.zip`). Recommendation: AniZip behind a `MappingProvider` trait with configurable base URL (MATCH-23). Confirm.

13. Settings save model (#36): no OK/Cancel and no Save buttons. Toggles and selects save on change; text fields save on Enter, on blur, on switching settings page and on leaving Settings, and text that does not parse stays unsaved with a message under the field.

14. Click and selection rules (#104): one set for every anime card and row. A left click opens the anime page, or toggles the item while anything in its collection is selected; Ctrl+click toggles, Shift+click selects a range, the checkbox toggles; right click opens the context menu, on the selection when the item is in it, else on the item alone (the selection is dropped); buttons inside an item act alone; double and middle clicks mean nothing (LIST-15 and SET-APP-03 dropped). Selection lives per collection (Anime List, Browse, Library); Home, Schedule and Now Playing have no selection. Keyboard: arrows move a visible focus, Shift+arrows extend, Space toggles, Enter opens, Ctrl+A selects all, Esc clears, Shift+F10 / the menu key open the menu. A drag that starts on empty space in a card grid draws a marquee and selects the cards it touches; Shift keeps the selection it started with (amended by Decisions 18).

15. Collection views (#111-#113): the Anime List and Browse are one collection view over one query model (#107) with one toolbar: filter field, season (Browse), Filters, On disk (the list; a filter pill on Browse), Sort, Group, view. Sort shows with cards and details and Columns with a table, whose headers sort. Cards and Table on both; the Details view (poster, synopsis, genres) only on Browse, where looking through a whole season benefits from it. Browse replaces the Search and Seasons pages. It opens on all seasons by popularity, without filters or grouping. With All seasons, or with text, AniList searches with the filters; a season picked is filtered locally. Clearing the text returns to that season.

16. List status tabs (UX.md N1): the Anime List page shows no status tabs while the sidebar lists the statuses with their counts; the tabs come back when the sidebar is collapsed or an icon rail.

17. Remove from list (UX.md F1): removing acts at once with an Undo toast instead of a confirmation. Removing more than ten entries at once still asks first.

18. Marquee selection (MOTION.md G5): extends Decisions 14 with rubber-band selection in card grids, started only on empty grid space so it never competes with a card click.

19. One search box (UX.md N4): the titlebar holds a stable "Search or jump" launcher for the command palette (anime, pages, commands, and "Search AniList / this computer for ..."). Each filterable page has its own filter field in its toolbar, so the titlebar box never changes meaning.

20. Card size gesture (MOTION.md G2): Ctrl+wheel or a touchpad pinch over a card grid steps the card size (small, medium, large), saved per page. There is no keyboard zoom: Ctrl+= / Ctrl+- stay the episode keys (LIST-06).

21. AnimeTosho is the default search source: a new install (or a saved settings file with no search source) defaults to AnimeTosho. Automatic downloads stay off by default, so Seiton still contacts no torrent site on its own until the user clicks Download, opens Releases, searches, or turns automatic downloads on. Saved choices and feeds from before #438 are kept, and a chosen source that was deleted is not silently replaced by another. Replaces TORRENTS.md D-2.

22. Built-in torrent client (#361): new installs download with the client inside Seiton (TOR-16); installs that saved another client keep it, without a notice. Replaces the earlier "no built-in BitTorrent engine". It downloads video files only, judged by extension and by content (#393), and opens no port on the router unless asked (UPnP is off). It uses the app's proxy (SET-ADV-01) unless it is given its own or none (SET-TOR-01), so torrents can go through a proxy while AniList does not. With a SOCKS5 proxy all its traffic goes through that, or it does not run; binding to a network interface and uTP come later (#392). Torrent streaming stays out of scope (NP-15).

23. Fewer settings: a choice almost nobody changes is fixed at its default. Gone are the Anime List page (SET-APP-04), the seven cache lifetimes (each kind keeps its own, DATA-10), the notification text, "Focus Seiton" after recognizing, the mpv poll interval, "Scan at startup" and "Rescan interval" (always at startup and every 30 minutes, because folder watching misses changes made while Seiton is closed), the download queue order and "Download notifications" (General > Notifications > Torrents decides). The account card above the settings page list is gone too: Account & Sync shows the same. Old settings files with these keys keep loading.



## Counts

Status columns count CORE and LATER items by their audit status (#15).

| Area | CORE | LATER | SKIP | Total | CORE done / partial / open | LATER done / partial / open |
|---|---|---|---|---|---|---|
| SHELL | 8 | 6 | 10 | 24 | 8 / 0 / 0 | 5 / 1 / 0 |
| UI | 15 | 7 | 4 | 26 | 14 / 1 / 0 | 7 / 0 / 0 |
| NAV | 9 | 4 | 3 | 16 | 8 / 1 / 0 | 3 / 0 / 1 |
| AIR | 5 | 1 | 0 | 6 | 5 / 0 / 0 | 1 / 0 / 0 |
| LIST | 10 | 6 | 3 | 19 | 8 / 2 / 0 | 5 / 0 / 1 |
| MEDIA | 8 | 4 | 2 | 14 | 6 / 2 / 0 | 4 / 0 / 0 |
| SRCH | 4 | 2 | 0 | 6 | 4 / 0 / 0 | 2 / 0 / 0 |
| SEAS | 1 | 4 | 1 | 6 | 1 / 0 / 0 | 4 / 0 / 0 |
| HIST | 2 | 2 | 0 | 4 | 2 / 0 / 0 | 2 / 0 / 0 |
| STAT | 0 | 3 | 1 | 4 | 0 / 0 / 0 | 3 / 0 / 0 |
| LIBR | 5 | 5 | 1 | 11 | 5 / 0 / 0 | 5 / 0 / 0 |
| NP | 11 | 3 | 1 | 15 | 10 / 1 / 0 | 3 / 0 / 0 |
| DET | 6 | 0 | 13 | 19 | 6 / 0 / 0 | 0 / 0 / 0 |
| MATCH | 16 | 3 | 4 | 23 | 16 / 0 / 0 | 3 / 0 / 0 |
| SYNC | 10 | 2 | 3 | 15 | 10 / 0 / 0 | 2 / 0 / 0 |
| DATA | 9 | 1 | 1 | 11 | 9 / 0 / 0 | 1 / 0 / 0 |
| TOR | 0 | 13 | 3 | 16 | 0 / 0 / 0 | 12 / 1 / 0 |
| SHARE | 0 | 0 | 7 | 7 | 0 / 0 / 0 | 0 / 0 / 0 |
| SET | 12 | 9 | 9 | 30 | 11 / 1 / 0 | 9 / 0 / 0 |
| **Total** | 131 | 75 | 66 | 272 | 123 / 8 / 0 | 71 / 2 / 2 |
