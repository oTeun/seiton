# Taiga GUI inventory (for Rust + GPUI port, AniList only)

Tags: [MAL] MyAnimeList-specific, [KITSU] Kitsu-specific, [WIN] Windows-only integration, [V1] only in legacy tree, [QT] only in Qt tree, [STUB] present in Qt tree but placeholder/unwired.

## 0. Which tree is which

Repo root: `taiga/` (single shallow commit dd2ed22 "Merge PR #1272 fix-linux-build").

| Tree | Path | Toolchain | Status |
|---|---|---|---|
| **Legacy "v1"** | `src/v1/` (ui in `src/v1/ui/`, resources in `src/v1/taiga/resource.rc`) | C++/Win32 (custom `win::` wrapper), ResEdit .rc dialogs, XML menus | The FULL-FEATURED shipped app (v1.x): 7 sidebar pages, settings w/ 7 sections, torrents, seasons, sharing (Discord/HTTP/mIRC/Twitter), stats, tray, balloons, MAL/Kitsu/AniList |
| **Current "v2"** | `src/gui/`, `src/track/`, `src/sync/`, `src/taiga/`, `src/main.cpp` | **Qt 6 (Widgets)**, `.ui` files, QSS themes, cross-platform, builds on Linux | An INCOMPLETE ground-up rewrite. Reads v1 `settings.xml`/data via `src/compat/`. Many pages/menu items are "TODO"/placeholder. Also contains sync code for Kitsu/MAL but AniList is default. |

Consequence for the port: v2 (Qt) is the design direction (layout, navigation, MediaDialog, cards view, update-session widget, single settings JSON), v1 is the feature checklist (torrents, seasons, stats, sharing, filters, recognition options, tray tips, etc).

**Resource files**: `src/v1/taiga/resource.rc` (dialogs) is in the clone. The menu definition `res/menu.xml` (loaded via `IDR_MENU`) is NOT in this shallow checkout (the `res/` dir is absent); I fetched it from GitHub master and saved it verbatim at `recon/menu.xml`. Menu inventory below is derived from it. v2 menus are in `src/gui/main/main_window.ui`. Qt `.ui`: `src/gui/main/main_window.ui`, `src/gui/media/media_dialog.ui`, `src/gui/settings/settings_dialog.ui`. QSS: `src/resources/styles/{main,light,dark}.qss`. Icons: `src/resources/icons/*.svg` (Material Symbols, ~47), `icons.qrc`.

---

# PART A — Qt tree (v2, `src/gui`) — the app being ported forward

## A1. Application shell (`src/taiga/application.cpp`)
- Single instance (QSharedMemory + QLocalServer): second launch activates first window (`Application::activatePreviousInstance`, `onNewConnection` -> `displayWindow()`).
- CLI options: `--debug` (adds " [debug]" to title), `--verbose`.
- Only left-button double-clicks are delivered (`Application::notify` swallows non-left DblClick).
- Translator loaded from `:/i18n` (`src/resources/translations/taiga_en.ts`).
- Window icon `taiga.png`; [WIN] Mica backdrop + dark titlebar (`src/gui/platforms/windows.cpp`), window shown after 50 ms opacity trick to avoid white flash.
- Data files: `settings.json`, `session.json` (`src/taiga/settings.cpp`, `session.cpp`); v1 -> v2 import from `v1/settings.xml` if no `settings.json` (`src/compat/`).

## A2. Main window (`src/gui/main/main_window.{cpp,hpp,ui}`)
- Size 1024x700 default, min 320x240; geometry saved/restored to session (`mainWindow.geometry`) on close. Title "Taiga" (+" [debug]"). Native menubar is created but **hidden** (`menubar->hide()`); menus are reached through toolbar "Menu" button.
- Layout: toolbar (top, non-movable) / horizontal QSplitter [navigation sidebar 200px fixed | QStackedWidget of pages] / Now-Playing bar (bottom of central widget, hidden until media detected) / status bar (32px min, permanent spinner widget at right).
- Splitter handle width 1, children not collapsible.

### A2.1 Toolbar (24px icons) — `initToolbar`
1. **Menu** (icon `menu`) — instant-popup QToolButton menu: Enable detection (checkable), Enable sharing (checkable), Enable synchronization (checkable), separator, Help submenu (the same `menuHelp`), separator, Exit.
2. spacer | **Search box** (QLineEdit, fixed 320px wide, placeholder "Search", clear button enabled) | spacer
3. **Synchronize** (icon `sync`, tooltip "Synchronize with <Service>", Ctrl+S) — disables the whole window while syncing, shows status "Authenticating with X..." / "Synchronizing with X...".
4. **Settings** (icon `settings`) — opens modal SettingsDialog.
5. **Profile** (icon `account_circle`) — [STUB] disabled placeholder; navigates to Profile page ("TODO: Profile").
(Order in toolbar: Menu, Synchronize, [spacer, search, spacer], Settings, Profile.)

### A2.2 Menus (defined in `main_window.ui`, all actions with icons in `initIcons`)
- **File**: Exit (`E&xit`, QuitRole, icon logout).
- **List**: Synchronize (Ctrl+S); separator; Export submenu: "Export anime list as Markdown..." , "Export anime list as MyAnimeList XML..." [STUB, not connected in main_window; the working export lives in List page "More" menu, see A5].
- **Library**: Folders submenu ("Add new folder..." [STUB: only shows QMessageBox with the dir]; folder list not populated); "Scan available episodes" [STUB unwired]; separator; "Play next episode" (Ctrl+N) [unwired in MainWindow; the action is placed on Library page toolbar]; "Play random anime" (Ctrl+R) [same].
- **Tools**: Enable detection (checkable, checked; wired to `track::media::detection()->setEnabled`), Enable sharing (checkable, checked; **not wired**), Enable synchronization (checkable, wired to `settings.syncEnabled`); separator; Profile; separator; Settings (PreferencesRole).
- **View**: "&Open Taiga" (default action; used by tray), separator, Back (Alt+Left), Forward (Alt+Right).
- **Help**: Support (F1 -> https://taiga.moe/#support), separator, Check for updates [disabled], Donate (-> https://taiga.moe/#donate; statusTip ":3"), separator, About Taiga (AboutRole).

### A2.3 Sidebar navigation (`navigation_widget.cpp`, `navigation_controller.cpp`, `navigation_item_delegate.cpp`)
QTreeWidget, no header, no indentation, fixed 200px, items 32px high, 10pt DemiBold, pointer cursor on enabled items, separators 16px (disabled, non-selectable). Items, in order:
1. Home (icon home) — [STUB] disabled, page says "TODO: Home"
2. Search (icon search) — page SearchWidget
3. --- separator ---
4. Anime List (icon list_alt) — expanded, has children, one per list status with live counter: **Watching, Completed, Paused (On hold), Dropped, Planning (Plan to watch)** (`anime::list::kStatuses`; child items use `empty` icon for indentation, last child flagged)
5. History (icon history) — with counter badge = sync queue count
6. --- separator ---
7. Library (icon folder) — page LibraryWidget
8. Torrents (icon rss_feed) — [STUB] disabled, "TODO: Torrents"
- (Profile page exists in the stack but has no tree item.)
- Startup page: Anime List > Watching if any Watching entries else Anime List (all).
- Refreshes on sync queue changes and `listEntriesFetched`.
- Navigation history: Back/Forward actions (Alt+Left/Right) + mouse Back/Forward buttons (global event filter, consumed so they don't click items); duplicate pages are removed from history and moved to end; Back/Forward actions auto enable/disable.
- Switching page clears the "Selection" status-bar message.
- Pages lazily constructed on first visit (`MainWindow::initPage`).

### A2.4 Status bar (`status_bar.cpp`, `status_bar_controller.cpp`, `spinner_widget.cpp`)
- Custom painted bar, 12px left/right message margins; messages are keyed by source with priority order (map key order): Sync, Export, Playback, Selection (enum in `status_bar_controller.hpp`); highest-priority message shown; permanent spinner at right spins if any source has `spin=true`.
- Messages: "Logged in as %1." ; "Synchronizing with %1... (%2)" (transfer progress, e.g. "45%" or "1.2 MiB"); "Authenticating with %1..."; "Deleting list entry... (%1)"; "Adding to list... (%1)"; "Updating list entry... (%1)"; "%1 is queued for update." (queued while unauthenticated); "Anime removed from database: %1"; service error text tagged with service name; "Exported list to %1." / "Could not export list to %1."; "Could not find episode #%1 (%2)."; selection summary "%n item(s) selected · %n episode(s) · %1 average".

### A2.5 Now Playing bar (`now_playing_widget.cpp`)
- Frame at bottom; 64px poster (2:3, radius 4, spinner while loading), title (elidable, DemiBold, click opens MediaDialog Details; right-click opens MediaMenu), details line "Watching|Watched · Episode N/M · <episode title>" (placeholder color), status row (16px icon + text), optional tooltip HTML: "Media player:", "Episode title:", "Group:".
- Poster click (left) opens anime page in browser.
- Update-state text: "List update in mm:ss[ (paused)]", "List will be updated when the media is closed", "List won't be updated: episode already watched | invalid episode number | file is outside of library folders", "Episode %1 is ahead of your progress (%2)", "List updated: episode %1 -> %2", "List update cancelled".
- Buttons (right): Countdown/WaitingForClose -> **Update now** (default) / **Cancel**; Confirming -> **Update to N** / **Ignore**; Cancelled -> **Update**.
- Status icons: sync (countdown), help (confirming), info (denied/cancelled), check_circle (committed, green), error (unrecognized media). Warning color for confirming/denied, success color for committed.
- Hidden when nothing playing and update session idle.
- Sources: `src/track/update_session.cpp`, `update_decision.cpp` (Allow/Confirm/Deny; reasons OutsideLibrary, InvalidEpisode, AlreadyWatched, SkipsAhead), `update_state.hpp`, `update_trigger.hpp` (AfterDelay, OnPlayerClose).

### A2.6 Tray icon (`src/gui/utils/tray_icon.cpp`, `initTrayIcon`)
- QSystemTrayIcon (if available), tooltip "Taiga". Menu: **Open Taiga** (default), separator, **Settings**, separator, **Exit**.
- Left click / double click / middle click -> restore + activate window. No "close to tray"/"minimize to tray" behavior exists yet in v2.
- Badge overlay on icon: green dot when detected media is recognized, red dot when not, none when nothing playing.
- Balloon (only one): title "Confirm list update", text "%1: episode %2 is ahead of your progress (%3)." — shown only when window not active; click -> displayWindow.

## A3. Shared list widgets (`src/gui/common`, `src/gui/models`)
### A3.1 PageWidget (`page_widget.cpp`): every page = top toolbar row (margins 16/8; QToolBar 18px icons, right-aligned; optional filters layout inserted on the left) + content.
### A3.2 Anime list — two view modes (`AnimeListContext::List` and `::Search`)
**List view (QTreeView, `anime_list_view.cpp`)**
- Columns (`AnimeListModel::Column`, header names): Title (295px), Progress (150px, painted progress bar), Duration (75, hidden), Rewatches (hidden), Score (75), Average (75; hidden in List context), Type (75), Season, Started (hidden), Completed (hidden), Last updated (110), Notes (hidden). In Search context Score and Last updated are hidden, Average shown.
- Header: first section movable, columns hideable/showable in code (no header context menu yet), sortable, alternating rows, row height 24px, faint grid lines, "No items found." painted when empty.
- Default sort: Title asc (session `animeList.sortColumn/sortOrder`); initial sort order per column: Title/Type/Notes asc, others desc.
- Score cell: single click opens inline combo-box editor with service rating list (`ListItemDelegate::createEditor`; only column Score editable).
- Double-click or Enter -> MediaDialog (Details page); middle-click -> play next episode (List) / open anime page in browser (Search); right-click -> MediaMenu; Ctrl/Shift multi-select (Extended).
- Tooltips on Title, Season, Last updated, Notes.
**Cards view (QListView icon mode, `anime_list_view_cards.cpp`, `anime_list_item_delegate_cards.cpp`)**: card 210px high, up to 4 columns (max item width 360), spacing 16, rounded 4. Poster (2:3, cover crop, spinner while loading) with progress bar overlay (if in list); title bar (10pt DemiBold); summary line "Type · N episodes · Season · Score"; three detail lines "(date range) (status)", genres, studios/producers; synopsis up to 5 lines (HTML stripped). Wheel scroll uses step actions. Same key/mouse handling as list view.
**Status bar selection text** — see A2.4.
**Filtering**: `AnimeListProxyModel` filters by year, season, type, airing status, list status (`anyStatus` for List page = not NotInList), and a **text filter** (case-insensitive substring across romaji/english/japanese/synonyms) bound to the toolbar search box (`textChanged`). (v1's advanced `id:`/`eps:` etc. syntax is NOT in v2.)
**Sorting** (`lessThan`): title (case-insens.), duration, average score, type, progress ratio (tiebreak by estimated episode count), rewatches, score, season (start date), started, completed, last updated, notes.

### A3.3 List page (`src/gui/list/list_widget.cpp`) — Anime List (all + per status)
- Toolbar: **Sort** (menu, checkable radio: Title, Progress, Duration, Rewatches, Score, Average, Type, Season, Started, Completed, Last updated, Notes — each with its own default direction), **View** (menu: List / Cards), **More** (menu: "Export as Markdown...", "Export as XML..." — folder picker "Select Export Location", output `animelist_<epoch>.md|xml`, status message).
- Status filter comes from the sidebar child selected.
- State persisted on close: sort column/order, view mode (`animeList.viewMode`, default List).

### A3.4 Search page (`src/gui/search/search_widget.cpp`)
- Filters row (ComboBoxes with placeholders, cleared with Escape via `combobox.cpp`): **Year** (current+1 down to 1940), **Season** (Winter/Spring/Summer/Fall), **Type** (TV, OVA, Movie, Special, ONA, Music), **Status** (Airing, Finished, Not yet aired; + Unknown), **List status** (Watching/Completed/Paused/Dropped/Planning; local filter only, no re-search).
- Toolbar: **Sort** (Title, Duration, Average, Type, Season, Started) — re-runs remote search if year+season not both set; **View** (List / Cards; default **Cards**).
- Search triggered on Enter in toolbar search box (and on filter changes); needs text or a filter; `sync::search(params)` (text, year, season, type, status, sort, sortOrder). Results accumulate via `searchCompleted`.
- Default filters when no session: current year, current season, type TV; default sort Average desc (`searchList.*` in session).
- Right-click menu = MediaMenu with Search context (no "Search" item; adds "Refresh").

### A3.5 History page (`src/gui/history/history_widget.cpp`, models `history_model/history_proxy_model`)
- QTreeView columns: **Title** (stretch), **Details** ("Episode: N" from history; queue items show action), **Last modified** (tooltip absolute time). Default sort Last modified desc; row 24px.
- Toolbar "More": "Clear history..." (confirm "Do you want to clear your history?"), "Clear queue..." (confirm "Do you want to clear the sync queue? Any changes not yet synchronized with %1 will be discarded.").
- Context menu: Details, Remove... (confirm "Do you want to remove this entry from history?" "<title> - Episode N").
- Double-click -> MediaDialog Details.
- Sidebar History counter = pending sync-queue count.

### A3.6 Library page (`src/gui/library/library_widget.cpp`, `library_menu.cpp`, `models/library_model.cpp`)
- Toolbar: **Location** combobox (placeholder "Location"; lists settings library folders; disabled if none), Play next episode (Ctrl+N action), Play random anime (Ctrl+R action), **More** (icon only, [STUB] no menu).
- QFileSystemModel tree, editable (rename), drag-and-drop InternalMove, alternating rows, columns: **Name** (stretch, colored), **Anime** (recognized title, stretch), **Episode**, Size, Last modified; Type hidden. Default sort Name asc.
- Double-click a file opens it (executables refused via `base::isExecutableFile`); Enter opens; Delete key deletes (confirm, moves to trash); F2 rename (EditKeyPressed).
- Context menu (`LibraryMenu`): Open (Enter), separator, Delete (Del) "Do you want to delete this file/folder? ... moved to the trash.", Rename (F2), separator (only if recognized), Details.

## A4. MediaMenu (context menu for anime; `src/gui/media/media_menu.cpp`)
Built in groups separated by separators. `isBatch` = >1 selected.
1. **Details** (Enter; single only). **Search** (single; jumps to Search page and fills search box; not in Search context). **Refresh** (Search context only; `sync::fetchAnime`). **External** submenu: AniDB, AniList, Anime News Network, Kitsu [KITSU], MyAnimeList [MAL], Reddit ("subreddit:anime title:<t> episode discussion", sort new), Wikipedia, YouTube (uses trailer id -> youtu.be else search). (AniList opens the anime page when AniList is the service; adult=true for NSFW.)
2. **Not in list**: "Add to list" submenu (Watching, Completed, Paused, Dropped, Planning). **In list**: single -> "Edit..." (MediaDialog List tab); batch -> "Edit" submenu: Date started (Clear / Set to date started airing), Date completed (Clear / Set to date finished airing / Set to last updated), Episode... (QInputDialog "Edit Episodes Watched"), Notes... (multiline "Edit Notes"), Score (radio list from current service's rating system; checked if all selected share score), Status (radio, checked if common). Then **Remove...** (Del; confirm "Do you want to remove selected items from your list?" with `<ul>` of titles; button "Remove").
3. **Open folder** (searches all library folders via `track::findFolder`; else info "Could not find folder for %1."). Single only: **Play** submenu: Next episode (#N) [only if N <= total], Last episode (#N) [if watched>0], Random episode [if episodes != 1], separator + "Episode" submenu (#1..#N, checkable, checked = watched) [if total>1], separator + "Start new rewatch" [if entry not rewatching, complete, and finished airing; sets Watching+rewatching, episodes 0, plays #1].
4. **Torrents** (single; [STUB] disabled placeholder).
5. **Copy** submenu: Title(s), Link(s) (anime page URLs). **Invert selection** (batch, with selection model). **Set as now playing...** (single, only when media playing but unidentified: adds detected title as synonym and links).

## A5. MediaDialog (`src/gui/media/media_dialog.{cpp,ui}`)
QDialog, title = preferred title; geometry + splitter state persisted (`mediaDialog.*`). Horizontal splitter: left poster (click opens anime page; spinner; resizes keeping aspect), right content. Header: Title label, "Alternative titles" label (romaji/english/japanese distinct from main). QTabWidget with icons (info, list_alt, settings):
- **Details** tab (read-only form): Titles (synonyms), Type, Episodes, Duration (only non-TV; "N per episode"), Status, Season (tooltip = date range), Score, Genres, Tags, Studios, Producers; Synopsis (QTextBrowser, HTML).
- **List** tab (visible only if entry exists): Episodes watched (spin, max=episode count), Times rewatched (spin), Status (combo of 5), Score (combo of service ratings **or** QDoubleSpinBox for AniList POINT_100 / POINT_10_DECIMAL), Date started + checkbox, Date completed + checkbox (min date = airing start), Rewatching checkbox, Notes (plain text). Behaviors: ticking Rewatching sets status Watching and resets progress 0 (if was completed & at max); unticking restores progress; choosing Completed auto-fills progress to episode count.
- **Settings** tab: group Titles: Display (editable combo of candidate titles, placeholder = preferred), Recognition (multi-line synonyms, one per line), Torrent search (line edit; not persisted in v2 accept); group Library: Folder (line edit + Browse "..." QFileDialog "Browse Folder").
- Buttons: standard OK/Cancel button box (saves entry via `anime::list::save` + settings via `anime::db.updateSettings`).
- **F5** refreshes poster + metadata. Auto-refetch if `anime::isStale`.
- Opened as a modeless, delete-on-close dialog; multiple can be open.

## A6. Settings dialog (Qt) — `src/gui/settings/settings_dialog.{cpp,ui}`, pages `settings_page_*.cpp`
Modal QDialog "Settings"; left QTreeWidget (24px rows, icons) + title label "Section" / "Parent / Child" + QStackedWidget + OK/Cancel (OK applies all pages then closes). Persisted to `settings.json` (`src/taiga/settings.cpp`) and accounts store (`src/taiga/accounts.cpp`).

Tree (page in **bold** = implemented; others show "TODO"):
- **Accounts** (icon account_circle)
  - Service combobox: AniList / Kitsu [KITSU] / MyAnimeList [MAL] (default anilist, key `sync.service`); only the group for the chosen service is visible.
  - AniList group: Username, Token (line edits; no OAuth flow yet).
  - Kitsu group [KITSU]: Email, Username, Password, Access token, Refresh token.
  - MyAnimeList group [MAL]: Username, Access token, Refresh token.
  - Checkbox "Enable automatic synchronization" (`sync.enabled`, default true).
- **Application** (web_asset)
  - Interface: Style (System + `QStyleFactory::keys()`, default "system", "fusion" on [WIN]; key `app.style`), Color scheme (System / Light / Dark; key `app.colorScheme`; "Takes effect after restarting the application.").
  - Titles: Title language (Romaji [default] / English / Native; key `library.titleLanguage`).
- Anime List — [STUB] disabled TODO.
- **Library** (folder): "Anime folders:" list + "Add folder..." (QFileDialog "Select anime folder", de-duped) + "Remove" (enabled on selection). Key `library.folders`.
- **Recognition** (check_circle)
  - Enable media detection (`track.detection.enabled`, default true); Detection interval 1-60 s (default 3; `track.detection.interval` ms).
  - Validation: "Ignore files outside of library folders" (`track.update.libraryOnly`, default false).
  - Anime list update: Delay spin 10-3600 s (default 120; `track.update.delay`); "Pause delay while player is not in focus" (default false); radio "Update after delay" (default) / "Update when media is closed (after delay)" (`track.update.trigger` = afterDelay|onPlayerClose).
  - Child **Media players**: "Detect the following media players:" checkable list from anisthesia `players.anisthesia` (type Default); unchecked names stored in `recognition.mediaPlayers.disabled`.
  - Child **Streaming**: "Detect streaming media in web browsers" (default false; `recognition.streaming.enabled`); group "Web browsers" checkable list (anisthesia PlayerType::WebBrowser).
- Sharing (share) [STUB TODO]: children Discord, HTTP, mIRC (all TODO).
- Torrents (rss_feed) [STUB TODO]: children Downloads, Filters (TODO).
- **Advanced** (warning): table "Setting / Value": Proxy type (HTTP default / SOCKS5), Proxy host, Proxy port (0="Not set"), Proxy username, Proxy password (masked). Keys `network.proxy.*`. Child Cache [STUB TODO].

## A7. About dialog (`about_dialog.cpp`)
QMessageBox "About Taiga", 64px app icon; rich text: "Taiga <version>", links (Website https://taiga.moe/, GitHub https://github.com/erengy/taiga, Discord https://discord.gg/yeGNktZ), Author erengy (Eren Okka), Contributors list (saka, Diablofan, slevir, LordGravewish, rr-, sunjayc, ConnorKrammer, Soinou, Jiyuu, ryban, tollyx, pavelxdd, gunt3001, synthtech, cnguy, CeruleanSky, Xabis, rzumer, Juplay, SacredZenpie), Donators (Farfie, snickler, Nydaleclya, WizardTim, Kinzer, MeGaNeKo, WhatsCPS, Jerico64, Xen the Greedy, "and other anonymous supporters"), Third-party components (Material Symbols, Qt, utf8proc, ...). **Easter egg**: double-clicking the icon changes the window title to "Orange" and starts `taiga::Orange` thread (`src/taiga/orange.cpp`).

## A8. Theming / visuals (`src/gui/utils/theme.cpp`, `src/resources/styles/*.qss`)
Light/dark QSS + `Theme::isDark()`, success/warning/error colors, SVG icon engine (`svg_icon_engine.cpp`, recolored to palette), Material Symbols icons: account_circle add_box arrow_back arrow_drop_down arrow_forward bar_chart check check_circle cloud_download content_copy create_new_folder delete edit empty error export_notes favorite folder grid_view help history home info list_alt lists logout menu more_horiz open_in_new pageview play_arrow progress_activity rss_feed search settings share shuffle skip_next sort sync warning web_asset. Progress bar painter in `src/gui/utils/painters.cpp`. Score rendering `src/gui/utils/rating.cpp` (AniList rating systems: POINT_100, POINT_10_DECIMAL, POINT_10 [default], POINT_5, POINT_3 -> combos or double-spinbox; user's system read from account `anilist.ratingSystem`).

## A9. Formatting rules (`src/gui/utils/format.cpp`)
- List status names: Not in list / **Watching / Completed / Paused / Dropped / Planning**. Airing: Unknown / Airing / Finished / Not yet aired. Type: TV, OVA, Movie, Special, ONA, Music. Season: "Winter 2024". Score shown as "%1%"-ish or per rating system. Durations "%1m". Relative times "%n minute(s)/hour(s)/day(s)/month(s)/year(s)" -> "X ago"/"in X". Episode ranges "a-b". Date ranges "A to B". Transfer progress "45%" or QLocale data size.

## A10. Keyboard/mouse shortcuts (v2 summary)
Ctrl+S sync; Ctrl+N play next; Ctrl+R play random anime; Alt+Left/Right back/forward; F1 support; Enter open details; Del remove (list/library/history via menu); F2 rename (library); F5 refresh (MediaDialog); Esc clears combobox filter; mouse Back/Forward buttons navigate; middle-click item = play next (List) / open web page (Search).

---

# PART B — Legacy Win32 tree (v1, `src/v1/ui`) — feature checklist

## B1. Main window "TaigaMainW" (`ui/dlg/dlg_main.cpp`, `dlg_main_controls.cpp`, IDD_MAIN 580x400, min 320x240, snap gap 10 [WIN])
- Layout: rebar with 3 bands (menubar toolbar; main toolbar; search toolbar+edit), sidebar tree (140px wide, `COLOR_3DFACE`), content pages, 3-part status bar.
- Title: "Taiga[ [debug]] – <display name>[ @ <service>] – <playing anime #ep> [(out of range)]". Tray tooltip: "Taiga\nWatching: <title> #<ep>".
- Position/size remembered (`program/position/*`, default 960x640, centered first time, `program/exit/remember_pos_size`), maximized state saved; "start minimized" (+minimize-to-tray hides window).
- First run (no account): TaskDialog "Welcome to Taiga! Would you like set up your account now?" Yes -> Settings > Services.
- Drop files onto window: debug-only parse test.
- Menubar toolbar buttons: `&File`, `&Services`, `&Tools`, `&View`, `&Help` (Alt-accelerators, F10/Alt toggles hot item, arrow keys navigate, hover switches drop-down) [WIN].
- Main toolbar (24px): **Synchronize** (tooltip "Synchronize list with <service>"), separator, **Library folders** (whole-dropdown "Folders" menu), **External links** (whole-dropdown), separator, **Settings** ("Change program settings"); debug builds: **Debug** button.
- Search toolbar: edit box (cue text changes by page — "Filter list or search <service>" on Anime List/Seasons; "Search <service> for anime" on Now Playing/History/Stats/Search; "Search for torrents" on Torrents), cancel-X button (hand cursor, appears when text non-empty), text remembered per page.
- Status bar: part0 message, part1 clock-icon "List update in mm:ss[ (waiting for media player to close)]" (only while an update is pending; tooltip same), part2 cross-icon "Cancel update" (click -> confirm TaskDialog "Would you like to cancel this list update?").
- Sidebar (`SidebarItems`): Now Playing (ViewContent 0), sep, Anime List (2), History (3; text becomes "History (N)" for queued updates), Statistics (4), sep, Search (6), Seasons (7), Torrents (8). Separators are unselectable/hand-drawn. Sidebar toggle via View > Show sidebar (`program/general/hidesidebar`).
- Navigation history (Back/Forward via XBUTTON1/2).
- Drag an anime from list onto: a status tab (changes status / adds to list), the search edit (fills title), sidebar Search (runs search), sidebar Torrents (torrent search) — cursor becomes "no" elsewhere.

## B2. Keyboard shortcuts (v1 `MainDialog::PreTranslateMessage`, list dialog, others)
- Global: Ctrl+F / F3 focus search; Esc clears search text (when focused); Enter runs search (Ctrl+Enter = local search only in Service mode); Ctrl+N play next episode of last watched anime (when list not focused); Ctrl+R random anime (when list not focused); Ctrl+S synchronize; F1 open https://taiga.moe/#support; **Alt+1..9** open library folder N; Ctrl+Tab / Ctrl+Shift+Tab switch status tabs (anime list, anime info); Mouse wheel forwarded to active page; mouse Back/Forward.
- F5 per page: Anime List = scan available episodes; History = refresh; Statistics = recompute; Search = refresh results; Seasons = refresh season data; Torrents = check feed; Anime Info = refresh metadata+image.
- Anime list: Enter = double-click action; Del = delete from list; Ctrl+A select all; Ctrl+C copy titles; Ctrl+O open folder; Ctrl+N play next; Ctrl+R play random episode; Ctrl+= / Ctrl++ / Ctrl+- / numpad +/- increment/decrement episode; Ctrl+0..9 (and numpad) set score 0..100 in tens.
- History: Ctrl+A, Enter (info), Del (remove selected). Search/Season: Enter = anime info. Torrents: Enter = download.

## B3. Menus (from `res/menu.xml`, copy in `recon/menu.xml`; runtime rebuilt in `ui/menu.cpp`)
**Main menubar**
- **File**: Library folders (submenu "Folders": one entry per library folder with `Alt+N`, separator, "Add new folder..."), Scan available episodes, sep, Play &next episode (Ctrl+N), Play &random anime (Ctrl+R), sep, E&xit.
- **Services**: Synchronize list (Ctrl+S; disabled while syncing), sep, submenus AniList (Go to my profile; Go to my stats), Kitsu [KITSU] (Go to my feed / library / profile), MyAnimeList [MAL] (Go to my panel / profile / history).
- **Tools**: Export anime list (submenu: "Export as Markdown...", "Export as MyAnimeList XML..." [MAL-format file; enabled only for MAL and AniList]), External links (submenu, user-editable: default entries MALgraph, AniChart, Monthly.moe, Senpai Anime Charts, Anime Scene Search Engine (trace.moe), Anime Streaming Search Engine (because.moe); "-" line = separator), sep, checkable toggles: **Enable anime recognition**, **Enable auto sharing**, **Enable auto synchronization**, sep, Settings.
- **View**: radio Now Playing, Anime List, History, Statistics, Search, Seasons, Torrents; sep; checkable "Show sidebar".
- **Help**: About Taiga, Donate (https://taiga.moe/#donate), Support (F1), sep, Check for updates.
- **Announce (Share) submenu**: Discord, HTTP, mIRC, Twitter (disabled when nothing is playing).
**Tray menu**: Open Taiga (default), sep, Folders (submenu), Services (submenu), External links (submenu), sep, Settings, sep, Exit. Tray left click/double-click activates window; right click shows menu [WIN].
**Anime list right-click ("RightClick")**: Information; Search (submenu: AniDB, AniList, Anime News Network, Kitsu [KITSU], MyAnimeList [MAL], Reddit, Wikipedia, YouTube, sep, Custom RSS feed, Nyaa.si); sep; Edit (opens anime edit); Delete from list... (Del); sep; Open folder (Ctrl+O); Scan available episodes (F5); sep; dynamic: Play episode (submenu #1..#N in columns of 12/13/26, checked = watched), Play last episode (#N), Play next episode (#N, Ctrl+N), Play random episode (Ctrl+R), Start new rewatch.
**Multi-select ("Edit")**: Set date started (Clear / Set to date started airing), Set date completed (Clear / Set to date finished airing / Set to last updated), Set episode..., Set score (per service rating list), Set status (5 radio), Set notes..., sep, Invert selection, sep, Delete from list....
**Score column right-click ("EditScore")**: rating list of current service; **Status hover-arrow click** also pops it.
**AnimeListHeaders (right-click column header)**: checkable Average score, Season, Type, sep, Date started, Date completed, Last updated, Progress, Score, Notes, sep, Reset to defaults.
**HistoryList**: Information (default), Delete (Del), sep, Clear history..., Clear queue... (enabled based on content/updating).
**SearchList**: Information (default), sep, Add to list (submenu of 5 statuses; disabled if already in list).
**SeasonList**: Information (default), Go to the web page, Watch trailer (disabled if none), sep, Refresh data, sep, Add to list (submenu).
**Season toolbar menus**: SeasonSelect (latest 2 seasons, per-year submenus back to 2010, decade submenus 2000s..1960s), SeasonGroup (Airing status / List status / Type), SeasonSort (Airing date, Episodes, Popularity, Score, Title), SeasonView (Images / Details).
**TorrentListRightClick**: Download torrent (default), View anime information, View torrent information, sep, Discard, Quick filters (Discard all torrents for this anime; Select this fansub group for this anime), sep, Search for more torrents with this title, Search for anime with this title.
**Script/format helper menus** (in Edit Format dialog "Add..."): Character (IRC characters: Bold, Color (16 mIRC colors 00-15), Italic, Reverse, Underline, Disable all; New line; Horizontal tab), Function ($and $cut $equal $gequal $greater $if $if2 $ifequal $lequal $len $less $lower $not $num $or $pad $replace $substr $triml $trimr $upper), Variable (%id% %title% %season% %animeurl% %image% %total% %watched% %score% %status% %rewatching% %notes% %file% %episode% %name% %group% %version% %audio% %resolution% %video% %checksum% %folder% %manual% %playstatus% %user%).

## B4. Anime List page (IDD_ANIME_LIST; `dlg_anime_list.cpp`)
- Tab strip (status): Currently watching, Completed, On hold, Dropped, Plan to watch, each with count "(N)". While a search text is typed the tabs deselect and list switches to **group view** (groups per status with "(N)" headers, plus "Not in list" group with search results).
- Rewatching entries appear under "Currently watching".
- Report-mode owner-drawn ListView, checkboxes off, row height 48 px in progress column drawing.
- **Columns** (key -> default visible / width / align / default sort): status icon (16px, non-resizable, tooltip "Now playing" or airing status), **Anime title** (300; asc), **Progress** (200; painted bar: watched, available-in-library, aired-estimated segments + "watched/total"; hover buttons "-1 episode", "+1 episode", score dropdown; tooltip lists missing episodes "Missing: #1|#3-5", "All episodes are in library folders", "Episode #N airing <weekday hh:mm>", "Aired: #N (estimated)"), **Score** (`user_rating`), Average (`anime_average_rating`; hidden by default), **Type**, **Season** (tooltip date range), Started (hidden), Completed (hidden), **Last updated** (relative time; tooltip absolute), Notes (hidden). Column order/visibility/width persisted (`program/list/columns`), header drag-reorder, resize, right-click header menu, Reset.
- Sort: click header toggles; primary+secondary sort remembered (`program/list/sort/column|column2|order|order2`, default anime_title asc). Default order per column: descending for rating/season/status/type/dates/progress/score, ascending for title/notes.
- Highlight new-episode-available rows (setting) and optionally float them on top; currently-playing row shows Play icon.
- Actions (setting) for double-click (default Info) and middle-click (default Play next): Do nothing / Edit details / Open folder / Play next episode / View anime info / View anime page.
- Drag & drop (see B1). Status bar: "N item(s) selected".
- Hover buttons on progress cell: "-" and "+" (single click; double-click also handled), score button opens rating menu.
- Context menu rules: on Score column -> EditScore menu; multiple selected -> Edit menu; else RightClick.
- **Search-box filter syntax** (`src/v1/media/anime_filter.cpp`): free words match titles/genres/tags/notes; prefixes `id: eps: title: genre: producer: tag: note: type: season: year: rewatch: duration: score: debug:` with operators `= >= > <= <`.

## B5. Now Playing / Anime Information dialog (IDD_ANIME_INFO 480x310; `dlg_anime_info.cpp`, `dlg_anime_info_page.cpp`)
- Modes: NowPlaying (embedded page 0) and AnimeInformation (modal-less popup "Anime Information", "(Refreshing...)" while fetching).
- Left: poster (click -> anime page), SysLink block; right: read-only title edit + two tabs "Main information" and "My list and settings" (Ctrl+Tab switches); OK/Cancel (hidden in NowPlaying or if not in list).
- **Page 1 (Main information)**: Alternative titles, Details (Type, Episodes, Status, Season, Genres/Categories [KITSU label "Categories"], Producers, Score), Synopsis.
- **Page 2 (My list and settings)**: Episodes watched (spin), Times rewatched (spin), Rewatching checkbox, Status combo, Score combo/edit+spin, Notes (cue "Enter your notes about this anime"), Date started/completed date pickers (yyyy-MM-dd), Local settings: Alternative titles ("separated by a semicolon"), "Use the first alternative title to search for torrents", Folder (+Browse), "Fansub group preference: None (Change)" (prompts input).
- **Now Playing page** (SysLink content): "Now playing: Episode N by <group>" + Edit / Add to list (status) / Share (Announce submenu) / Watch next episode links; when not recognized: candidate list "Taiga was unable to identify this title, and needs your help. Please choose the correct anime..." with [?] info links, scores, "Not in the list? Search for more."; when idle: "Continue Watching:" (up to 20 links, PlayNext), "Scan available episodes ... try a random one?", "You've watched N episodes last week.", "There are at least N new episodes available in library folders.", "Recently Started Airing", "Recently Finished Airing", "Upcoming", [MAL] "View upcoming anime" link.

## B6. History page (IDD_HISTORY; `dlg_history.cpp`)
Grouped ListView: groups "Queued for update" and "History"; columns Anime title, Details ("Add to list", "Remove from list", Episode, Score, Status/Rewatching, Times rewatched, Notes, Date started/completed), Last modified; alternating row tint; icons for add/delete/update. Double-click/Enter = Info; Del removes selected (blocked with error while update in progress: "History cannot be modified while an update is in progress."). Context: HistoryList menu.

## B7. Statistics page (IDD_STATS; `dlg_stats.cpp`)
Sections: **Anime list** (Anime count, Episode count, Time spent watching, Time to complete, Mean score, Score deviation), **Score distribution** (10-bar chart; labels 10..1, or 5.0..0.5 for Kitsu [KITSU] rating), **Local database** (Anime count, Image files, Torrent files with sizes), **Taiga** (Connections made (+failed), Uptime, "Tigers harmed").

## B8. Search page (IDD_SEARCH; `dlg_search.cpp`)
Grouped ListView (groups "Not in list", "In list"); columns Anime title (400), Type (60), Episodes (60), Score (60), Season (100), sortable (per column default order + typed compare). Search executed from top search box (remote via service; Ctrl+Enter = local title search). "No results found for "…"." TaskDialog. Enter/double-click = info. Context menu SearchList.

## B9. Seasons page (IDD_SEASON; `dlg_season.cpp`)
- Toolbar: Previous season, Next season, **Select season** (dropdown; text = "<Season Year>, from <date range>"), separator, **Refresh data** ("Download anime details and missing images"), separator, **Group by** [Airing status | List status | Type], **Sort by** [Airing date | Episodes | Popularity | Score | Title], **View** [Images | Details]. Toolbar dropdown labels read "Group by: X", "Sort by: X", "View: X".
- List: grouped tiles; Images view (poster grid with a small caption depending on sort key) or Details tiles (Aired, Episodes, Genres/Categories [KITSU], Producers, Score, Popularity ("#N" or "N users" for AniList)). Empty text: "Please select a season." / "No anime found for <season> season." / "No anime found for "…".".
- Hover tooltip: "N eps. • popularity" / genres / producers. Middle-click opens anime page. Text filter from search bar. Persist: last season, group, sort, view (`program/seasons/*`; defaults group=Type, sort=Title, view=Details/tiles).
- Context menu SeasonList.

## B10. Torrents page (IDD_TORRENT; `dlg_torrent.cpp`, `src/v1/track/feed*.cpp`)
- Toolbar (16px, with text): **Check new torrents** (label shows countdown "[mm:ss]" if auto-check on; Ctrl+click reloads cached feed), sep, **Download marked torrents**, **Discard all**, sep, **Settings** (jumps to Settings > Torrents > Discovery).
- Grouped checkbox ListView: groups Anime / Batch / Other. Columns: Anime title (240), Episode (60; "Vol. N", "vN" suffix), Group (100), Size (70), Video (100; resolution+terms), S (seeders), L (leechers), D (downloads), Description (200), Filename (200), Release date (190). Checked = selected for download; Shift+click range check; status "Marked N torrents."; alternate row tint; gray text for inactive, blue for new episode.
- Double-click / Enter downloads item; context menu TorrentListRightClick. Feed states: Selected/Discarded(Normal|Inactive|Hidden). Discards are archived (`archive_maxcount` 1000).
- Balloon "New torrents available" with `» title #ep` lines and "Click to see all." (click -> Torrents page); status messages "There are new torrents available!" / "No new torrents found." / "Successfully downloaded the torrent file." / "Found magnet link for the torrent file." / "Torrent download error: …" / "Searching torrents for "…"...".

## B11. Settings dialog "TaigaSettingsW" (IDD_SETTINGS 430x285; `dlg_settings.cpp`, `dlg_settings_page.cpp`)
Left TreeView (24px icons) + title bar + TabControl pages + OK/Cancel. Sections and tabs (all keys from `src/v1/taiga/settings_keys.cpp`; defaults shown):

### Services (globe)
- **Main**: "Active service and metadata provider" combo (AniList [default] / Kitsu [KITSU] / MyAnimeList [MAL]; changing when list non-empty confirms "Do you want to change the active service…" and clears local DB; blocked if queue non-empty); "Synchronize automatically at startup" (`account/myanimelist/login`, default false). Note text: "Taiga is unable to synchronize multiple services at the same time."
- **MyAnimeList** [MAL]: Username (not email), "Authorize..."/"Re-authorize..." (PIN/auth code dialog), link "Create a new MyAnimeList account".
- **Kitsu** [KITSU]: Email, Password (Base64-stored), links "Create a new Kitsu account" / set profile URL.
- **AniList**: Username (not email), "Authorize..." / "Re-authorize..." (PIN input dialog "AniList Authorization: Please enter the PIN shown on the page…"), link "Create a new AniList account". (AniList rating system default POINT_10.)
### Library
- **Folders**: list of library folders (Folder column, add via "Add new..." / drag-drop / Remove), tip "You can drag and drop folders here."; "Detect new files and folders under library folders" (real-time monitor, default true, `anime/folders/watch/enabled`).
### Application
- **Anime list**: Actions: Double click / Middle click combos (Do nothing, Edit details, Open folder, Play next episode, View anime info, View anime page; defaults Info / Play next); Appearance: Title language preference (Romaji default / English / Native); "Highlight anime if next episode is available in library folders" (default true) + "Display highlighted anime above others" (false); Progress: "Display aired episodes (estimated)" (true), "Display available episodes in library folders" (true).
- **General**: Startup: "Start automatically with Windows" [WIN] (false; registry), "Start minimized" (false), "Check for application updates" (true), "Scan library folders for available episodes" (false); System tray: "Close to tray" (false), "Minimize to tray" (false); External links (multi-line "Name|URL", "-" = separator; default list in B3).
### Recognition
- **General**: Validation: "Ignore files outside of library folders" (false), "Ignore if episode number is greater than next episode" (false); Behavior (recognized): "Notify me" (true), "Go to Now Playing" (true); (not recognized): "Notify me" (true), "Go to Now Playing" (false); List updates and automatic sharing: Delay (seconds, default 120), "Media player must be in focus" (false), "Wait for media player to close" (false), "Ask for confirmation" (true).
- **Media players**: "Enable media player detection" (true), checkable grouped list "Supported media players" with select-all header checkbox (from `players.anisthesia`). [WIN]
- **Streaming media**: "Enable streaming media detection" (false); providers list all default true: AnimeLab, Anime Digital Network, Anime News Network, Bilibili, Crunchyroll, Funimation, HIDIVE, Jellyfin Web App, Plex Web App, Roku Channel, Tubi, Veoh, VIZ, VRV, Wakanim, Yahoo View, YouTube. Note: browsers Chrome/Firefox/Opera; best with English UI.
### Sharing
- **Discord** [WIN-ish, Discord RPC]: "Update rich presence" (false); Options: "Display username in tooltip" (true), "Display episode release group" (true), "Display elapsed time" (true); note about Discord desktop client.
- **HTTP**: "Send HTTP request" (false), URL, "Edit format string..." (default `user=%user%&name=%title%&ep=%episode%&eptotal=$if(%total%,%total%,?)&score=%score%&picurl=%image%&playstatus=%playstatus%`, sent as POST body).
- **mIRC** [WIN, DDE]: "Send message" (false), "Edit format string...", "Send to all connected servers" (false), `Use "/me" action` (true), DDE service name (default "mIRC"), "Test connection", channels radio: Active channel (default) / All open channels / Custom (comma separated; default "#kitsu, #myanimelist, #taiga").
- (Twitter: keys and `AnnounceToTwitter` menu item exist, no settings page — dead feature.)
### Torrents
- **Discovery**: RSS feed for new releases combo (default tokyotosho; presets AniDex, nyaa.net, nyaa.si, minglong, ShanaProject, SubsPlease, TokyoTosho), RSS feed for searching (default nyaa.si w/ `%title%`), "Check new torrents automatically" (true), Interval minutes 10-3600 (default 60), when new: Notify me (default) / Download immediately.
- **Downloads**: queue sort (episode number | release date) x (ascending | descending), "Use anime folders as the download folder" (true), "If no anime folder is set, use this folder instead" + folder combo + browse (false), "Create a subfolder using the anime title as its name" (false), "Open downloaded .torrent files" (true) with radio default app / custom app + path (default qBittorrent path), note about clients supporting download-folder (aria2, Deluge, PicoTorrent, qBittorrent, Transmission, uTorrent).
- **Filters**: "Enable torrent filters" (true), list (Name, Applies to: "All" or "N anime"; checkbox per filter, funnel icons by action), toolbar: Add new filter..., Delete filter, Move up, Move down, Import filters..., Export filters... (text blob), Reset filters (confirm).
### Advanced
- **Settings**: warning label + editable Name/Value list (double-click prompts "Advanced Setting" input), keys: Disable certificate revocation checks (`sslnorevoke` false), Episode notification format (balloon format default `$if(%title%,%title%)\n$if(%episode%,Episode %episode%$if(%total%,/%total%) )$if(%group%,by %group%)\n$if(%name%,%name%)`), Proxy host/username/password, Remember main window position and size (true), Reuse active connections (true), UI theme (default "Default"), Library file size threshold (10 MiB), Library media player path, Recognition ignored strings, Look up parent directories (true), Media detection interval (3 s), Kitsu partial library (true) [KITSU], Discord Application ID, Torrent archive limit (1000), Download path for .torrent files, Use magnet links if available (false).
- **Cache**: checkboxes History, Image files, Torrent files, Torrent history with item/size counts; "Clear".

## B12. Other dialogs
- **Anime edit/info dialogs** (B5); **Input dialog** (IDD_INPUT: prompt, edit, optional spin, OK/Cancel; used for episode number, notes, fansub, PIN, advanced setting, import/export filter text).
- **Edit Format** (IDD_FORMAT): rich-edit format string, live Preview, Add... (script menu B3), Reset, OK/Cancel.
- **Torrent filter wizard** (IDD_FEED_FILTER "Add New Filter"/"Edit Filter"; 3 pages, Back/Next/Finish/Cancel): Page 0 preset list (Title, Details) — presets: (Custom); [Fansub] Anime; Discard bad video keywords; Prefer new versions; defaults: Select currently watching; Select airing anime in plan to watch; Discard dropped; Discard and deactivate not-in-list anime; Discard watched and available episodes; Prefer high-resolution files. Page 1: name, conditions list (Element/Operator/Value) with toolbar Add/Delete/Up/Down, Match (All conditions | Any condition), Action (Discard matched items | Select matched items | Prefer matched items to similar ones), Discard type (Default | Deactivate discarded items | Hide discarded items). Page 2: limit to anime list ("Currently limited to: …").
- **Add/Edit Condition** (IDD_FEED_CONDITION): Element (File name/category/description/link/size, Anime ID, Episode title, Anime date started/ended, episode count, airing status, type, notes, watching status, Episode number/version/availability/fansub group/video resolution/video type), Operator (is, is not, is greater than [or equal to], is less than [or equal to], begins with, ends with, contains, does not contain), Value combo (context-specific presets e.g. 10 MiB/100 MiB/1 GiB, %watched%, %total%, True/False, 1080p/720p/480p/400p, h264/x264/XviD).
- **About** (IDD_ABOUT; rich text, same content as B/A7 incl. Twitter, MAL club, Kitsu group, AniList thread links; Orange easter egg).
- **Update** (IDD_UPDATE "Checking updates..." progress) and **Software Update** (IDD_UPDATE_NEW: release notes rich-edit, Current version, Download / Skip) [WIN self-updater].
- **Task dialogs / message boxes** (`ui/ui.cpp`): Delete List Entries; Clear History; Clear Queue (Delete / Merge / Cancel); "Do you want to update your anime list?" with buttons "Update ... episode from X to N", "Update and move ... set as completed/watching", "Cancel", checkbox "Don't ask again, update automatically"; "Could not find any episode to play."; "Folder Not Found ... set it manually?"; "Would you like to set library folders first?"; change-service confirmation; service-change blocked (queue); mIRC DDE errors/success ("mIRC is not running.", "DDE initialization failed.", "DDE connection failed. Please enable DDE server from mIRC Options > Other > DDE.", "Successfuly connected to DDE server! Current channels: …"); "MyAnimeList authorization succeeded/failed" [MAL]; "Taiga is up to date!"; "Could not download the latest update."; Set Last Watched Episode Number; Set Notes; Advanced Setting; Export location pickers ("Select Export Location"), "Add a Library Folder", "Select Anime Folder", "Select Torrent Application", "Select Download Folder".

## B13. Tray balloons / notifications (`taskbar.Tip`, TipType) [WIN]
- Now Playing (recognized): title "Now Playing", text = notify format (default `title \n Episode N/M by group \n name`), click -> Now Playing page.
- Not recognized: title "Media is not in your list" + "Click here to view similar titles for this anime." click -> SearchAnime(title).
- Update failed: title "Update failed", "Title: …\nReason: …\nClick to try again." click -> retry queue; MAL-not-approved variant -> History page [MAL].
- New torrents (see B10).
- Tray tooltip text; icon; `WM_TASKBARCREATED` re-add; Win7 taskbar list [WIN].

## B14. Other WIN integrations
[WIN]: autostart registry key, DDE mIRC, Discord RPC, taskbar/tray, TaskDialog/Rebar/Toolbar/SysLink/RichEdit controls, file-system monitor (ReadDirectoryChangesW), default `.torrent` app lookup, self-updater (NSIS `setup/Taiga.nsi`), window snapping (`win::Snappable`).

## B15. Service-specific bits inside the GUI [MAL]/[KITSU] summary
[MAL]: Services > MyAnimeList submenu; MAL auth page; "Export as MyAnimeList XML"; "View upcoming anime"; not-approved update failure balloon; MAL rating list (0..10 with names Appalling..Masterpiece); MAL search/anime page URLs.
[KITSU]: Services > Kitsu submenu; Kitsu email/password page; Kitsu rating systems (regular/simple/advanced) and 0.5-step score labels; "Categories" label; "partial library" advanced setting; Kitsu page URL/search; Seasons popularity format.
In Qt v2 tree: `src/sync/kitsu/`, `src/sync/myanimelist/` sync code and Settings > Accounts groups exist for both — drop them in the port.

---

## Item counts (approximate, top-level entries counted once each)
Qt tree (Part A): ~ 150 items. Legacy tree (Part B): ~ 330 items (menus ~ 120 entries, settings options ~ 95, list columns 22 across pages, dialogs 15, shortcuts ~ 30, notifications 5).

## Source-of-truth files to re-read while porting
Qt: `src/gui/main/main_window.ui`, `main_window.cpp`, `navigation_widget.cpp`, `now_playing_widget.cpp`, `src/gui/media/media_menu.cpp`, `media_dialog.{ui,cpp}`, `src/gui/settings/settings_dialog.{ui,cpp}`, `src/gui/list/list_widget.cpp`, `src/gui/search/search_widget.cpp`, `src/gui/common/anime_list_*`, `src/gui/models/*`, `src/taiga/settings.cpp`, `src/taiga/session.cpp`, `src/track/update_*.cpp`.
Legacy: `src/v1/taiga/resource.rc`, `recon/menu.xml` (from GitHub `res/menu.xml`), `src/v1/ui/menu.cpp`, `command.cpp`, `dlg/dlg_main*.cpp`, `dlg_anime_list.cpp`, `dlg_settings*.cpp`, `dlg_torrent.cpp`, `dlg_season.cpp`, `taiga/settings_keys.cpp`, `ui/ui.cpp`.
