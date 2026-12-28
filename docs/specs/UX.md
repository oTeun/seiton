# Seiton UI/UX overhaul

Status: proposal v1 (2026-10-21). Scope, per the product owner: "UI UX everything". That covers
the design system, every page, feedback and errors, navigation, keyboard and accessibility,
motion and gestures. Motion and gestures are specified in detail in [MOTION.md](MOTION.md); this
document is the umbrella and sets the order of the work.

Ground rules that do not change: offline-first (a missing network is a normal state), Decisions 14
(click and selection rules), the performance budgets in AGENTS.md, and theme tokens only (no
`px()` for text).

---

## 1. Method

- **The running app.** Debug build of `main` @ 61e54a9 under Xvfb (recipe in the
  headless-screenshots memory). Seeded with 40 popular anime from Kitsu with their AniList ids
  (10 Watching, 12 Completed, 4 Paused, 3 Dropped, 11 Planning), history rows and sparse library
  files for the Watching entries. Captured every page in the light and dark themes, at
  1320 × 880 (the default) and 900 × 620 (about the minimum), plus hover, the context menu,
  keyboard focus and the palette.
- **A real outage.** During the audit **the AniList API was down** ("temporarily disabled due to
  severe stability issues"). That made it an honest test of the offline and error states.
- **Code.** Greps for tokens, hovers, focus, undo and error paths, cross-checked against the
  screenshots.

Two things looked wrong but were artifacts of the seed data, and are **not** findings: History
rows without details (seeded with `{}`), and "Synced" on the anime page while signed out (seeded
with a `remote_id`).

## 2. What already works and must survive

- Offline-first messaging in the status strip, and the History "Everything is on AniList / Sync
  now" card.
- The welcome checklist on first run, and empty states on most pages.
- The Library page: the per-episode strip (watched, up next, file here, no file) is clear and dense.
- Episode cards (#144–#149), the hover preview (#110), the frosted context menu and the palette.
- The selection and keyboard model of Decisions 14, and the virtualized collections.
- The light paper theme and the dark theme both look calm and consistent at the colour level.

---

## 3. Findings

Severity: **H** = hurts every session or misleads, **M** = noticeable friction or inconsistency,
**L** = polish.

### 3.1 Consistency (the design system leaks)

| # | Sev | Finding |
|---|---|---|
| C1 | M | **Five page-header patterns.** Anime list: 20 px title + count + underline tabs. Search: eyebrow "BROWSE ANILIST" + title + summary line. Seasons: a ~34 px title with arrows, a date range and pill tabs. Schedule: eyebrow "This week" + date-range dropdown. History, Statistics and Torrents: title + subtitle. The left content edge moves between 261, 269, 273 and 277 px from page to page. |
| C2 | M | **Four tab styles.** Underline (list statuses, Library), outlined segmented (Schedule, Torrents, Settings), a dark filled pill (Seasons), and a segmented choice (Title language). |
| C3 | M | **The view-switch order changes per page.** Anime List shows Table, Cards; Search shows Cards, Table; Seasons shows Cards, Table, Details (`collection::modes()` puts the default first). The same button sits in a different place on each page. |
| C4 | H | **Three error presentations.** Schedule puts the error only in the status strip, while the page claims "Nothing airing this week". Search shows a red danger banner **and** "0 results". Seasons shows an orange banner **and** a second warning empty state with the same message. |
| C5 | L | **Freshness wording differs**: "Not updated yet" (Schedule), "Not downloaded yet" (Seasons), "cached, checked 2 min ago" (Torrents). |
| C6 | M | **Tokens exist but aren't used.** There are 864 raw `px()` padding, margin and gap values against 21 uses of `SPACE_*`, with a long tail of one-off values (3, 5, 7, 9, 14 and 18 px: about 120 uses). There are 75 raw corner radii (2–12 px) and 11 different wash alphas (0.03–0.25) where 3–4 named levels would do. |
| C7 | L | **Context menu icons are inconsistent.** Some items have icons and others don't ("Search on", "External links", "Copy title"), so the label column jumps. |

### 3.2 Hierarchy and density

| # | Sev | Finding |
|---|---|---|
| D1 | H | **The Anime List header never scrolls away.** Title, tabs, a row of filter pills and a separate sort row take ~230 px (26 %) at 880 px tall and ~300 px (more than half the content area) at 620 px. Search and Seasons already scroll their header with the items (`Layout::top_scrolls`); the List doesn't. |
| D2 | M | **Every table row has a "Score" button**, even when nothing is scored. It's a column of identical boxes that reads as noise. |
| D3 | M | **A "New" badge on nearly every card.** It means "next episode on disk", which in a well-fed library is true for almost everything. When everything is new, nothing is. |
| D4 | M | **Two numbers for one fact on Home cards.** The overlay says "26 / 37" (watched), the caption says "Ep 27 of 37" (next). |
| D5 | M | **Card grids leave a ragged right gutter.** Cards have a fixed width (`CARD_W`) and are left-aligned: ~110 px stays empty at 1320 px, and at 900 px three columns leave a gap. |
| D6 | L | **The Play pill in table rows** is right-aligned inside the title cell and varies in width ("Play 8" vs "Play 10"), so it doesn't form a column. |
| D7 | L | **Statistics tiles** wrap 4 + 2 and leave an empty half row. "6 days, 15 hours, 42 minutes" wraps onto two lines. |

### 3.3 Readability and contrast

| # | Sev | Finding |
|---|---|---|
| R1 | H | **The anime page's banner meta line** ("TV · 2016 · 13 episodes · 83% average") can't be read over bright banner art, in both themes. The scrim only darkens the bottom of the banner. |
| R2 | M | **A keyboard-focused card fills entirely with the accent colour.** Its title and caption then sit on purple with low contrast, so the focus looks like a selection. |
| R3 | L | **Home hero "Open anime page"** is plain text over the image, with no button affordance. |

### 3.4 Feedback, errors and trust

| # | Sev | Finding |
|---|---|---|
| F1 | H | **No undo** except "Undo last episode" (which is just -1). Status changes, score, dates and Remove can't be undone. Remove uses a confirmation dialog instead. The sync queue already settles for 10 s before pushing (SYNC-03), so undo is cheap: cancel or merge the queued patch. |
| F2 | H | **All feedback goes to the 24 px status strip**, in 11 px text at the bottom-left, far from where you acted. There are no toasts. Messages also outlive their page: the Schedule load error was still showing in the strip on Search. |
| F3 | H | **Errors look like empty states** (C4). An outage reads as "you have nothing", which is the most damaging misreading an offline-first app can produce. |
| F4 | L | **"Queue 0" is always in the strip**, and every sidebar status shows "0" on an empty list. Both are noise when there's nothing to say. |

### 3.5 Navigation and information architecture

| # | Sev | Finding |
|---|---|---|
| N1 | M | **The list statuses appear twice**: as sidebar children with counts, and as tabs on the page with the same counts. Two controls for one state, using 70 px of vertical space. |
| N2 | M | **Back loses your scroll position.** `Shell::render` resets the offset on every page change, including Back and Forward. |
| N3 | M | **The sidebar never adapts to the window.** At 900 px it stays 236 px (26 % of the window). Nothing in the app reacts to window width (no breakpoints). |
| N4 | M | **The titlebar search box changes meaning per page** ("Filter your list · Enter searches AniList", "Filter the schedule…", "Search AniList · Ctrl+Enter searches…"). On Search, its key-hint chips cover the placeholder, which is cut off mid-word ("searche"). |
| N5 | M | **The hover preview opens on top of the card**, at the cursor. It covers the card's own title and the neighbouring cards. |
| N6 | L | **Now Playing is a dead end when idle.** It says "Nothing playing", even though Home knows the next episode to play. |
| N7 | L | **The context menu has 17 items** in one flat list. "Move to" marks the current status with a hover-like wash instead of a check. |

### 3.6 Keyboard and accessibility

| # | Sev | Finding |
|---|---|---|
| A1 | H | **No visible focus after Tab.** Three Tab presses after clicking a sidebar item showed no focus indicator anywhere. `focus::control` exists, but the ring isn't visible on these controls (or focus lands on something that draws none). |
| A2 | M | **Palette ranking.** Typing "fri" ranks "Focus previous anime" and **"Remove from list"** (destructive) above any anime title. Loose subsequence matches rank too high, and a destructive command shouldn't surface from a fuzzy match. |
| A3 | L | **Small text.** Status strip and badge text is 10.5–11 px; at UI size 16 the smallest text should be ≥ 12 px. |

### 3.7 Small windows

| # | Sev | Finding |
|---|---|---|
| W1 | M | **Anime page at 900 px.** The "My list" card drops below the hero at its fixed width, and the rest of that row stays empty. |
| W2 | M | **Filter pills wrap onto a third toolbar row** at 900 px (see D1). |

### 3.8 Motion

All of MOTION.md §1: nothing animates out, 52 hover styles snap, there are no press states, page
changes are hard cuts, wheel scrolling is choppy on Windows, content pops in, and tabs and
collapsibles jump.

---

## 4. Proposal

### 4.1 Design-system foundation (`seiton-ui`)

1. **Tokens**, enforced by a CI grep test in `seiton-ui` that fails on new raw values in
   `app/src` (existing ones on an allow-list that only shrinks):
   - Spacing: `SPACE_2XS 2`, `XS 4`, `XS_SM 6`, `SM 8`, `SM_MD 10`, `MD 12`, `LG 16`, `XL 24`, `2XL 32`, `3XL 48`.
     Off-grid values go to the nearest step.
   - Radius: `RADIUS_SM 4` (badges, chips), `MD 6` (controls), `LG 8` (art), `CARD 12`,
     `DIALOG 16`, `FULL`.
   - Wash levels: `wash::HOVER 0.06`, `PRESSED 0.10`, `SELECTED` (the existing
     `selected_bg`), `SUBTLE 0.03`. `ink` is replaced by named surface levels in the same way.
   - Type ramp: `TEXT_CAPTION 12` becomes the floor (A3), `BODY 13`, `TITLE 15`, `SECTION 17`,
     `PAGE_TITLE 22`. One weight scale.
   - Motion tokens: MOTION.md §3.1.
2. **`page_header(...)`**, one component for every page (C1): an optional eyebrow, the title,
   an optional count or summary, a right-hand action slot, and an optional tab row. The left edge
   and max width come from `CONTENT_MAX_W` and the page gutter. Seasons and Schedule keep their
   prev/next arrows, inside the title slot at the standard size.
3. **Two tab styles only** (C2):
   - **Underline tabs** for page-level sections (list statuses on narrow windows, Library,
     Torrents, Settings sections).
   - **Segmented control** for choosing a mode in place (My list / All airing, title language,
     view mode, surfaces).
   - The dark Seasons pill becomes underline tabs.
   - Both get the sliding indicator (MOTION.md §4.5).
4. **`notice(...)` and `error_state(...)`** (C4, F3): one inline banner with severity (info,
   warning, error), message, cause and actions. The rules:
   - **A failure is never an empty state.** A page that failed to load shows the error state and
     **cached data where it has any** ("Showing the schedule from 2 hours ago").
   - The banner sits under the page header; the page body shows content, or the error state when
     there is nothing at all.
5. **View switch** (C3): a fixed order everywhere (Cards, Table, Details), with icons and
   tooltips. Each page's default view is a separate setting.
6. **Menu kit** (C7, N7): an icon column that is always reserved, a check mark for the current
   value, section labels, and submenus for groups longer than five items.

### 4.2 Feedback system

1. **Toasts with undo** (F1, F2): `seiton_ui::toast` in the bottom-right, stacked to 3 at most.
   They appear with `Presence` (MOTION.md §3.2) and pause on hover; Esc dismisses the newest.
   - An edit shows "Moved *Frieren* to Completed · **Undo**" for 6 s. Undo restores the previous
     entry through `Store::apply_edit`, so the queued patch merges or cancels before the 10 s
     settle runs out. After a push, undo is simply another edit.
   - **Remove from list** loses its confirmation dialog and gets a toast with Undo (Gmail
     pattern). Bulk Remove of more than 10 entries keeps the dialog.
   - Background results that need attention get a toast too: scan finished with N
     unrecognized, or a torrent sent to the client.
2. **The status strip** keeps only *ambient* state: connectivity, sync progress, account and the
   queue when it's non-zero (F4). A page's error belongs to that page (F2, C4) and is cleared when
   you leave it.
3. **Inline confirmation for small edits**: changed values flash the accent colour, progress bars
   ease, and the sync icon crossfades (MOTION.md §4.7).

### 4.3 Shell and navigation

1. **Status tabs or status sidebar items, not both** (N1). Recommendation: keep the sidebar
   children (always visible, with counts) and drop the page tabs. The tabs come back only when the
   sidebar is collapsed or narrow. This needs a Decisions entry.
2. **The Anime List header scrolls away** (D1): `top_scrolls` like Search and Seasons. Once
   scrolled, a 44 px compact bar stays: title, the active-filter count, sort, and the view switch.
   This is the standard large-title-collapses pattern. **One toolbar row**: filter pills on the
   left, and sort, group, columns and view on the right, with a "Filters (3)" overflow when it
   doesn't fit (W2).
3. **A responsive shell** (N3): below 1100 px window width the sidebar collapses to an icon rail
   (48 px, tooltips, counts as dots). Below 900 px it becomes an overlay. G4 drag-resize and
   snapping come from MOTION.md §5.
4. **Scroll restore and directional transitions** (N2): MOTION.md §4.4.
5. **The titlebar search** (N4) is a single stable role: "Search or jump (Ctrl+K)". Typing shows
   one dropdown with sections: *In your list* (local filter), *AniList* (Enter), *Commands*
   (palette). The per-page filter moves into each page's toolbar as a filter field, so the
   placeholder never changes and the key hints never overflow.
6. **The hover preview is anchored beside the card** (N5): right of the card, or left when there
   is no room, aligned to the cover's top. It never covers the card. It opens without delay
   when you move to the next card (MOTION.md §4.8).

### 4.4 Content and pages

| Page / component | Changes |
|---|---|
| **Anime card** | One progress number: the overlay shows **watched / total**, and the caption shows status-specific text ("Next: ep 27 · on disk", "Completed · ★ 9"). The "New" badge only means *something changed since you last looked* (episode aired or file arrived in the last 7 days, or since last seen) (D3). Focus becomes a 2 px accent ring with a 2 px offset; selection is a check + accent hairline + a subtle wash, never a full fill (R2). The grid **fills the width**: columns = floor(width / min card width) and cards stretch to share the remainder, within a min/max so posters stay sharp (D5). |
| **Anime table row** | Score shows "–" muted, and the score menu opens on hover or click (D2). Play gets its own fixed-width column (D6). |
| **Home** | The hero gets two real buttons, Play and Details (R3). Shelves get arrow buttons and an edge fade when they overflow, plus horizontal wheel and touchpad scrolling. The welcome checklist steps become **buttons** that go to the right page and tick off when done; it disappears once all three are done. |
| **Anime page** | A real banner scrim: a top-to-bottom gradient plus a blur of the banner behind the meta block, keeping contrast ≥ 4.5:1 for the meta line (R1). The narrow layout (W1) stacks the hero and puts *My list* next to the details at full width. Score "-" becomes "Not scored". |
| **Now Playing** | Opened only while media is active (or an automatic-update Undo / skip-ahead confirmation is pending), and kept after a watched episode until the user goes elsewhere. The episodes are a carousel; after one is over it glides to the next, which starts by itself after 10 seconds (NP-01). Name, episode, carousel, bar and buttons never move between states: the bar is the progress of what is in the middle (playback, countdown, download), and one watched button says and changes what the list knows (NP-05). The blurred picture of that episode lies behind it. Opens for an episode played from Seiton; else reached from the bottom bar, Home hero, or launcher; no sidebar row and no idle view. |
| **Schedule** | An error state with the cached week (C4). Freshness reads "Updated 2 h ago · Refresh" everywhere (C5). |
| **Search** | No "0 results" when the request failed (C4). Recent searches appear in the empty state. |
| **Seasons** | Standard header (C1), underline season tabs (C2), one error presentation (C4). |
| **Statistics** | An auto-fit tile grid (no orphan half rows), and durations as "6 d 15 h" with the full value in a tooltip (D7). |
| **Torrents** | Standard header and tabs. The client status dot gets a label ("qBittorrent · not running"). The title column truncates in the middle (keeping the episode suffix visible). |
| **Settings** | Already the most consistent page. It adopts the new tokens and the sliding tabs. No account card above the page list, no Anime List page, and one Clear cache row (FEATURES.md Decisions 23). |
| **Context menu** | Grouped as Primary (Details, Play next, Watched next / Undo), then Move to (with a check), Play, Library, Torrents, then a Share/Links submenu, then Remove (N7, C7). |

### 4.5 Keyboard and accessibility

1. **A focus-visible ring everywhere** (A1): a 2 px accent ring with an offset, drawn by
   `focus::control` for every focusable element, shown only after keyboard navigation (not on
   click), like CSS `:focus-visible`. Add a test that walks the Tab order on each page and checks
   that every stop renders a ring.
2. **Palette ranking** (A2): exact prefix, then word start, then substring, then subsequence,
   with a minimum score for subsequence matches. Anime titles and pages come before commands
   unless the query starts with `>` (the VS Code convention). Destructive commands need a word
   match and keep their confirmation or undo.
3. **Contrast**: check text on surfaces and art against WCAG AA (4.5:1 for body text, 3:1 for
   large text and icons) in both themes. Add a unit test over the theme tokens (it's pure and
   lives in `seiton-ui::theme`).
4. **Reduced motion and UI size** (UI-18, UI-19) carry through every new component. Test
   layouts at UI size 20.

### 4.6 Motion and gestures

Everything in MOTION.md, with its §6 decisions (all in).

---

## 5. Product decisions this changes (FEATURES.md "Decisions")

Each one lands as a Decisions entry in the PR that implements it:

1. List status tabs on the page are dropped while the sidebar shows the statuses (N1).
2. Remove from list: undo toast instead of confirmation, except bulk removal of more than 10
   entries (F1).
3. Marquee selection in card grids extends Decisions 14 (MOTION.md G5).
4. The titlebar search becomes a single "Search or jump" box; per-page filters move into the page
   toolbars (N4).

## 6. Order of work

One issue per PR (AGENTS.md). PRs that touch the same hot file (`shell.rs`,
`crates/ui/src/anime.rs`, `pages/mod.rs`, `collection/mod.rs`) are merged in sequence. Sizes:
S < 1 day, M 1–3 days, L > 3 days. `M#` refers to the issue list in MOTION.md §7.

**Wave 0: foundation (mostly invisible)**

1. Tokens: spacing, radius, wash levels, type ramp, and the raw-value CI test with an allow-list.
   (M)
2. Motion foundation: tokens, `Presence`, `Spring`, and the hover-cost measurement (M1, M2). (M)
3. Spikes: wheel interception and horizontal touchpad phases (M3). (S)
4. `page_header`, `notice` / `error_state`, the two tab styles, the menu kit. (M)
5. A repeatable UI snapshot script (Xvfb + seeded demo data + a page tour in light/dark and two
   sizes) under `scripts/`, so every UI PR can attach before/after screenshots. (S)

**Wave 1: trust and feedback (the H findings)**

6. Error vs empty: every page that can fail uses `error_state` with cached data (C4, F3, C5). (M)
7. Toast + undo system; Remove via undo; status strip limited to ambient state (F1, F2, F4). (L)
8. Focus-visible ring + Tab-order test (A1). (M)
9. Palette ranking (A2). (S)
10. Anime page banner scrim and contrast tests (R1, A3). (S)

**Wave 2: layout and navigation**

11. Pages adopt `page_header` and the two tab styles (C1, C2, C3). (M, split per page group if the
    diff gets big)
12. Anime List header scrolls away, compact sticky bar, one toolbar row (D1, W2). (M)
13. Status tabs vs sidebar (N1), with its Decisions entry. (S)
14. Responsive shell: icon rail below 1100 px, overlay below 900 px (N3). (M)
15. Scroll restore + directional page transitions (N2, M8). (M)
16. Unified titlebar search (N4), with its Decisions entry. (L)

**Wave 3: content polish**

17. Card: one progress number, "New" rules, focus vs selection, a grid that fills the width (D3,
    D4, D5, R2). (M)
18. Table row: score placeholder and Play column (D2, D6). (S)
19. Home: hero buttons, shelf arrows and edge fade, the checklist as actions (R3, onboarding). (M)
20. Anime page narrow layout (W1). (S)
21. Now Playing idle "Continue" (N6). (S)
22. Statistics grid and durations (D7). (S)
23. Context menu restructure (N7, C7). (S)
24. Hover preview anchored beside the card + warm handoff (N5, M14). (S)

**Wave 4: motion** (MOTION.md M4–M7 and M9–M15). It can be interleaved from Wave 1 on: M5
(exit animations) depends only on `Presence`.

**Wave 5: gestures** (MOTION.md M16–M18).

## 7. Verification

- Every PR's "How to test" names the page > control path, the light and dark themes, a narrow
  window (900 × 620), reduced motion on, and UI size 20 where layout changes.
- Before/after screenshots from the Wave 0 snapshot script go in UI PRs.
- Pure checks get unit tests: the token CI test, palette ranking, the contrast test,
  `Presence` / `Spring`, the gesture recognizer, and the grid column fit.
- The budgets are unchanged: cold start < 400 ms, < 120 MB RSS with 1000 entries, exe < 30 MB,
  and no frames requested at rest.

## 8. Implementation status (2026-10-22)

Everything above landed in one PR (with MOTION.md), with these differences:

- **Below 900 px** the sidebar stays the icon rail instead of becoming an overlay. The rail
  already fits at the 900 px minimum window width, and an overlay would hide the page it
  navigates.
- **One toolbar row** (D1, W2): the filter field and pills wrap onto a second line when the
  window is narrow, instead of folding into a "Filters (n)" button. The compact bar that stays
  after scrolling does show "Filters (n)".
- **Context menu** (N7): the links are their own group (Open on AniList, Search on, External
  links, Copy title, Copy link) rather than a Share submenu; Play keeps its submenu.
- **The titlebar search** (N4) opens the command palette rather than its own dropdown. The
  palette is that dropdown: anime and pages first, then "Search AniList for ..." and "Search
  this computer for ...", then commands.
- **Colours** (added after review): the theme is two picked colours, a background and an
  accent, with no separate light/dark mode (and no following the OS). The background is the
  content panel exactly; the shell, cards and popovers step a fixed amount of oklch
  lightness away from it (lighter on a dark background, the shell darker on a light one)
  and keep its hue and saturation. Text is near-white or near-black, whichever reads, each
  level pushed out until it meets its contrast. The accent keeps its hue and share of the
  gamut in every tone; its fill is the pick, and its text tone moves only as far as 4.5:1
  needs. Settings > Appearance has eight presets (Midnight, the default, Graphite = the old
  dark theme, Crimson, Forest, Ember, Paper = the old light theme, Sky, Rose) plus a picker
  for each colour: hue, saturation and brightness sliders (saturation and brightness on a
  gentle curve with more travel near 0) and a hex field. The slider positions are saved, so
  black or grey keeps its hue. Old
  settings migrate to the same look (`AppearanceSettings::migrate_colours`).
- **Superseded later (Browse):** Search and Seasons are one page, Browse, and the Anime List and
  Browse share one toolbar row: field, season (Browse only), a "Filters (n)" button that folds out
  the pills, On disk (Anime List only; a pill on Browse), Sort, Group, view. Columns only shows
  with a table, Sort only without one. Recent searches, the genre buttons, the key hints in the field, Browse's `⋯` menu
  and Invert selection are gone (FEATURES.md Decisions 15).
- **Not done:** the Tab-order test that checks a ring on every stop (A1; the ring itself is
  fixed), and the per-page default view setting (C3: each collection keeps its last view, and
  a new one starts in its default).
- **Superseded later:** Idle Now Playing (N6) and the sidebar's Now Playing row were removed.
  Now Playing opens for an episode played from Seiton, else from the bottom bar, Home hero, or
  launcher while playback (or an Undo / skip-ahead question) is active. Whoever is on it after a
  watched episode keeps it until they go elsewhere (NP-01).
- **Superseded later (menus & pages simplification):** Single-anime context menu slimmed to Play
  episode N, Mark episode N watched, Status/Score submenus, Find torrents, Open folder, Open on AniList and
  Remove (Watch trailer, Torrent preferences and Search on live in the anime page's More menu
  only; External links and single-item Copy removed). Empty launcher shows next episodes to
  watch instead of all pages; the one playing opens Now Playing, one on disk plays, the others open the anime page. Anime page
  drops the refresh button (F5 stays), deduplicates Details against the eyebrow, keeps official
  site and streaming links only, drops the Automatic downloads card, auto-saves Title & files,
  makes genre/tag chips open Browse, and offers Delete file… on downloaded episode cards.
  Library drops scan summary, duplicate counts, legend, and rules banner; Not recognized keeps
  Match…/Ignore always visible; Files hides the inspector until an item is selected. Statistics
  drops the Storage card. Torrents Feed opens on My list with All one click away and emits no
  toast per checked box. History drops the "Activity" heading.
