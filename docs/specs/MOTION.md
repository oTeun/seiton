# Seiton motion overhaul (UI-06 follow-up): animations, transitions and gestures

Status: proposal v1 (2026-10-21). Owner crates: `seiton-ui` (motion vocabulary, primitives) and
`app` (call sites). Feature ids: UI-06 (motion), UI-19 (reduced motion), UI-01 (shell), MEDIA-12
(episode cards), NAV-* (navigation). Product rules this must respect: Decisions 14 (click rules)
and NAV-13 (no drag-drop onto the sidebar), performance budgets in AGENTS.md (no polling timers,
cold start < 400 ms, < 120 MB RSS with 1000 entries).

Goal: the app should feel smooth and responsive. Feedback shows up at once, nothing pops, and
every movement tells you where something came from or went. Animation is a tool here, not
decoration. Anything used hundreds of times a day stays fast or instant.

---

## 1. Audit: what exists today

### 1.1 The foundation is good and mostly unused

`crates/ui/src/motion.rs` already has an exact CSS `cubic-bezier` solver, Zeron's preset table,
`Tween` / `Animated` (retargetable, frame-requesting only while moving) and `ReduceMotion`
(UI-19, wired into gpui's `cx.reduce_motion()`). `crates/ui/src/hover.rs` adds keyed hover fades.

| Primitive | Used by |
|---|---|
| `fade_in`, `fade_quick` | **nobody** |
| `menu_in` | `menu.rs`, anime context menu, torrents menus, command palette |
| `dialog_in` | `dialog.rs` |
| `MENU_OUT`, `TAB_SLIDE` | **nobody** (presets only) |
| `Animated` | sidebar width (`RESIZE`) and sidebar list height (`COLLAPSE`) in `shell.rs` |
| `hover_amount` / `hover_listener` | titlebar + caption buttons (`chrome.rs`), episode cards |
| raw `with_animation` | toggle thumb, spinner, skeleton pulse, episode shake / flash / sync spinner |

### 1.2 Gaps (by how much they hurt the feel)

1. **Nothing animates out.** Menus, dialogs, the palette and the date picker are removed by
   setting their state to `None`, so they vanish within a frame. `MENU_OUT` exists, but nothing
   keeps an element mounted while it leaves.
2. **52 instant `.hover(|s| ..)` swaps** plus `group_hover` opacity pops on cards (Play pill,
   checkbox, -/+ steppers, row thumb). UI-06 already lists this as an open audit item.
3. **No press feedback.** There is no `.active(..)` style anywhere (0 matches), so a click only
   registers when its result arrives.
4. **Page switches are hard cuts.** `Shell::render` swaps the page and calls
   `scroll.set_offset(0)` in the same frame (`shell.rs:352`). Back and Forward look the same as a
   sidebar jump, and going Back loses your scroll position.
5. **Scrolling is choppy with a mouse wheel on Windows.** gpui-windows sends wheel input as
   `ScrollDelta::Lines`, and the div scroller applies it at once, so every notch jumps a line
   height. Precision touchpads are already smooth (`ScrollDelta::Pixels` from Direct
   Manipulation). Code-driven scrolls (go to episode, torrents keyboard scroll, scroll to top)
   jump too.
6. **Content pops in.** Posters and banners switch from spinner to image in one frame. The
   Now Playing bar appears and disappears without animation, which makes the whole content card
   jump by its height. Status strip messages swap without a fade.
7. **State changes jump.** Tabs move their selected wash instantly, even though a `TAB_SLIDE`
   preset exists. The synopsis "Show more" snaps open. Progress bars and episode counters jump
   after +1. Episode pages change without a transition.
8. **The hover preview (#110) pops** after gpui's fixed 500 ms tooltip delay, and it waits the
   full delay again on every neighbouring card.

### 1.3 What the gpui fork (zeronsh/zui @ 18a89af) offers

Checked in the pinned checkout:

- `with_animation` / `Animation` (oneshot, `.repeat()`, custom easing), `request_animation_frame`
  (notifies **the current view only**; dirty marks walk up to ancestors, and sibling `.cached()`
  views stay cached).
- **No div transforms** (no scale, rotate or translate on divs). SVGs have `Transformation`. To
  scale, either grow an image inside a clipping frame (the episode art `ZOOM` does this) or
  animate size. To move, use `relative()` + `top` / `left` offsets, which, like a CSS transform,
  leave siblings where they are.
- `Window::with_edge_fade`, frosted backdrop blur (fork-only).
- **Gestures:** `PinchEvent` is emitted on Windows (Direct Manipulation), X11 and Wayland.
  `ScrollWheelEvent.touch_phase` carries Started/Moved/Ended for touchpad pans. `MouseButton::
  Navigate(Back/Forward)` is supported and already bound in `shell.rs:559`. `LongPressEvent` and
  touch taps exist but are touch-screen only.
- `tooltip_show_delay(..)` on an element, which makes "warm" tooltips possible (section 4.8).

### 1.4 The performance constraint

A hover fade calls `request_animation_frame` from the view that renders it, so the **whole page
view re-renders every frame** while the fade runs. Collections (Anime List, Browse,
Library) are virtualized with gpui's `ListState` (`pages/collection/mod.rs`, `Line`), so that cost
is bounded by the lines on screen, not by the 1000 entries. Pages that are not virtualized (Home
shelves, History, Torrents tables, the anime page's episode grid) re-render everything they
show. That is still worth one measurement before adding hover fades to every card (section 3.5).

---

## 2. Principles

These are standard motion-design rules (Material, Fluent 2, Apple HIG; the "frequency vs.
delight" rule), adjusted for a desktop tracker that people use every day.

1. **Respond at once, finish gently.** The first frame of feedback appears within one frame of
   the input. Only the settle-in is eased. Hover-in is fast and hover-out is slower (asymmetric).
2. **The more often it happens, the less it animates.** Keyboard focus moves, arrow-key
   selection, typing, the palette filtering results and +1 from the keyboard are instant or
   ≤ 100 ms. Big animations are kept for rare, spatial events: opening an anime page or the Now
   Playing bar appearing.
3. **Motion explains space.** Forward slides in from the right, Back from the left. Menus grow
   from their trigger. Things that leave go back where they came from. Anything without a spatial
   story only fades.
4. **Enter slower than exit.** An exit takes about 60–70 % of the matching entrance. The user has
   already decided to leave, so don't make them wait.
5. **Always interruptible.** Every animation can be retargeted mid-flight from its current value
   (`Animated` already does this). Input during an animation is never ignored or queued.
6. **Small distances.** Slides are 4–12 px with a fade, never full-width pushes. Scale changes are
   ≤ 3 % on cards and ≤ 8 % on art.
7. **No layout shift without motion.** If something changes the size of its parent (Now Playing
   bar, Show more, sidebar list), its height eases, so the content below glides instead of
   jumping.
8. **Accessibility wins.** With reduced motion (UI-19), movement becomes an instant cut. A fade
   up to 100 ms may stay where a cut would be confusing (Apple's "dissolve instead of slide").
   Nothing loops while reduced motion is on, except progress spinners.
9. **Zero cost at rest.** No timers. A frame is requested only while something moves (the
   existing rule). The animated element lives in the smallest view possible.
10. **One vocabulary.** Every call site uses semantic tokens (`motion::ENTER_BASE`, ...), never
    ad-hoc milliseconds, so the overall feel can be tuned in one file.

---

## 3. Foundation (crate `seiton-ui`, mostly not user-visible)

### 3.1 Semantic motion tokens

Replace the per-widget preset list with a small scale (the old names become aliases, so existing
call sites keep compiling). Values follow Fluent 2's duration ramp, so Windows users will find
the timing familiar:

| Token | ms | Curve | For |
|---|---|---|---|
| `MICRO` | 90 | `EASE_OUT` | press down / up, checkbox tick, chip toggle |
| `FAST` | 140 | `EASE_OUT_QUINT` | hover-in, tab indicator, tooltip in, menu out, page enter |
| `BASE` | 200 | `EASE_OUT_QUINT` | menu in, toggle, collapse, crossfades, dialog out |
| `SLOW` | 260 | `EASE_OUT_EXPO` | dialog in, Now Playing bar |
| `LONG` | 450 | `EASE_OUT_EXPO` | first-load entrance, success flash |
| `HOVER_OUT` | 260 | `EASE` | hover-out (the asymmetric partner of `FAST`) |

Curves: `ENTER` = expo / quint out, `EXIT` = 115 ms `EASE_OUT_QUINT` (ease-out too: a close answers
the click at once instead of starting slow and snapping shut; #366). `MENU_IN`, `MENU_OUT` and
`DIALOG_IN` use `EASE_OUT_QUINT` as well,
`MOVE` = `EASE_TAILWIND` (on-screen elements moving between two positions).

`HoverFades` gets the asymmetric pair: `set(hovered=true)` uses `FAST` and `set(false)` uses
`HOVER_OUT`. Today both directions use 320 ms `EASE`, which makes hover-in feel slow. The
episode cards were slowed down on purpose in #149, so they keep their own spec (see §6, open
question 1).

### 3.2 `Presence`: exit animations

A small state machine, modeled on Zeron's `Popup<T>` (`begin_close` / `finish_close` /
`reap_popup` in Zeron's `crates/ui`):

```text
Hidden ──open──▶ Entering ──(done)──▶ Shown ──close──▶ Exiting ──(done)──▶ Hidden
                    ▲                                     │
                    └──────────── open (retarget) ────────┘
```

- `Presence<T>` holds the payload (the menu model, dialog kind, ...) through `Exiting`, so the
  element stays mounted while it animates out. Pages call `presence.close()` instead of
  `self.menu = None`.
- Exiting elements stop taking hits (no `occlude`, no listeners), so a click during the exit
  goes to whatever is underneath.
- It is evaluated from render like `Animated` (no gpui animation ids), so remounts never replay
  it. It is pure and has unit tests.

### 3.3 `Spring`: motion for gestures and retargeting

Bezier tweens can't carry velocity. A drag released mid-swipe, or a smooth scroll retargeted by
the next wheel notch, needs a damped spring (`stiffness`, `damping`, `mass`, with a `response` /
`damping_ratio` constructor like SwiftUI). It is pure, has unit tests (it settles, never
overshoots when critically damped, and is continuous when retargeted) and offers the same
`value(reduced) -> (f32, moving)` API as `Animated`.

### 3.4 Smooth scrolling

`seiton_ui::scroll::smooth(..)` wraps a scroll container:

- **Wheel notches (`Lines`)**: intercept in the capture phase, stop propagation, and add
  `lines × line_height` to a target offset. Ease toward the target with a critically damped
  spring (about 120 ms to settle). Quick notches build up speed naturally, as in Chromium or
  Edge.
- **Touchpad (`Pixels`)**: pass through untouched. It is already smooth, and adding lag would
  feel worse.
- **Code-driven scrolls** (`scroll_to(.., Smooth)`): go to episode, scroll to top, keyboard
  page-down in torrents, palette results.
- With reduced motion, all of this is instant.

This is a spike (S-1). If capture-phase interception doesn't work with gpui's div scroll
listener, fall back to code-driven smooth scrolls only.

### 3.5 Measure, then keep animations in small views

Before adding hover fades to cards (gap 2), measure the frame time while a hover fade runs on the
heaviest pages: the Anime List Cards view at a large window size, the anime page with a full
episode grid, and the Torrents feed (gpui profiler). Then pick:

- **If cheap enough** (well under a 60 Hz frame on the reference machine): keep the global
  `HoverFades` and re-render the page.
- **If not**: give each card its own animated layer, a small cached entity per *hovered* card,
  created on hover-in and dropped after hover-out ends, so only that layer re-renders.

Add a debug-only assertion or test helper that checks no frame is requested at rest (principle 9).

---

## 4. The catalogue, surface by surface

Effort: S = under a day, M = 1–3 days, L = more. Value: ★ to ★★★.

### 4.1 Buttons, chips, rows: press and hover (★★★, M)

- Press: on mouse-down, the wash steps up one level (`wash(0.06)` → `0.10`) within `MICRO`; it
  eases back on release. Icon buttons also shrink their icon to 94 % (SVG `Transformation`
  scale, which works today).
- Hover: move the 52 `.hover(..)` sites in `seiton_ui::button`, `tabs`, `menu` rows, cards, table
  rows and sidebar rows onto the hover fade. Do it in the shared widgets first, which covers most
  sites; page-local hovers follow.
- Cards: fade the `group_hover` reveals (Play pill, checkbox, steppers) instead of popping them;
  give the cover a subtle 3 % image zoom inside its clip, like the episode art; and brighten the
  border hairline.
- Menu rows: the highlight follows the keyboard **instantly** (principle 2) and fades only on
  mouse hover.

### 4.2 Menus, popovers, palette, date picker, selects (★★★, S–M)

- Entrance stays `menu_in` (now `BASE` + `ENTER`), but its **origin follows the anchor**: menus
  that open below rise down 4 px, menus that open above drop up 4 px, and submenus slide 4 px in
  from the parent side.
- Exit through `Presence`: `FAST` + `EXIT`, opacity to 0 and 2 px back toward the origin.
- The command palette opens fast (`FAST`), because it is a keyboard tool. Its result list never
  animates while you type.
- The selected-row highlight in selects and the palette **slides** between rows (`MOVE`, `FAST`)
  on mouse moves and jumps on arrow keys.

### 4.3 Dialogs (★★, S)

- The scrim fades in (`BASE`). The card fades in and rises 8 px (`SLOW`); it exits with a fade
  and a 4 px drop (`BASE`, `EXIT`).
- Destructive confirmations (Remove...) get no extra flourish. Calm is the right tone for them.

### 4.4 Navigation and pages (★★★, M)

- **Directional page enter**: `Nav` already knows whether a move is a push (sidebar, open anime)
  or Back/Forward. The content card's page layer enters over `FAST`, with opacity 0.75 → 1 plus a
  4 px offset: from the right on push and Forward, from the left on Back, and a 4 px rise for
  sidebar switches between siblings. Pages change many times a session, so this stays close to
  invisible (#366). Only the incoming page animates. The old page is not kept
  alive for a crossfade, which halves the cost and avoids double-rendering two heavy pages.
- **Scroll position restore** on Back/Forward (not an animation, but the biggest "this feels
  native" win here). Store the offset per history entry; restore it before the enter animation
  starts.
- **Re-clicking the active sidebar item** smooth-scrolls the page to the top (a common app
  pattern).
- **Sidebar selection indicator**: the selected wash slides between items (`MOVE`, `BASE`)
  instead of jumping. Live counts get a short accent pulse when they change (§4.7).

### 4.5 Tabs and segmented controls (★★, S)

Use `TAB_SLIDE` for real: tabs measure their bounds while painting (the same canvas trick as the
episode grid width), and one indicator element animates `left` / `width` between them with
`MOVE` + `FAST`. Settings sections, the List/Cards view switcher and the torrents tabs all get it
from `seiton_ui::tabs`.

### 4.6 Content loading (★★, S–M)

- **Image fade-in**: posters, banners and stills fade in over `BASE` (banners over `SLOW`) **only
  when they finished decoding while visible** (`Entry::Loading → Ready` in `posters.rs`).
  Already-cached images draw at once. Otherwise every page revisit would flash.
- **Skeletons instead of spinners** wherever the shape is known: card grid, anime page header,
  episode grid. `skeleton_bar` exists. Then the skeleton → content crossfade runs over `BASE`.
- Spinners stay for small, unknown-shape work (sync icons, buttons in progress).

### 4.7 Feedback for edits and sync (★★★, M)

- **Progress bars** ease their width over `BASE` after +1, -1 or Mark watched. An optimistic
  edit animates at once, because the store applies it locally.
- **Changed values** (episode counter, score, sidebar counts, "History (N)") don't roll their
  digits, which hurts readability. Instead the text flashes from `theme.accent` back to its
  normal color over `LONG`.
- **Sync state icons** (cloud waiting → spinning → done / warning) crossfade over `FAST`. On
  success, a brief check appears and fades after about 900 ms.
- **Checkboxes and selection**: the fill and check fade in over `MICRO` with a 90 → 100 % check
  scale (SVG transform). Selected washes fade over `FAST`. Selecting with Shift+click range
  selects all rows **instantly**: a stagger would make it feel slow.
- **Not-aired shake** (episode card) stays. Reuse it for any refused action (`motion::shake`).

### 4.8 Hover preview (#110) and tooltips (★★, S)

- The preview fades in and rises 4 px (`FAST`).
- **Warm handoff**: once a preview has opened, moving to another card within about 300 ms shows
  its preview with **no delay** (`tooltip_show_delay(0)`), as macOS and Radix tooltips do. That
  makes scanning a grid with previews much quicker.
- Plain text tooltips: a fade only, `FAST`.

### 4.9 Shell chrome (★★, S–M)

- **Now Playing bar**: slide up from the bottom of the main column and grow its height over
  `SLOW`, so the content card shrinks smoothly. On hide, reverse it over `BASE`. The candidate
  picker (NP-12) expands with `COLLAPSE`.
- **Now Playing's carousel** (NP-01): moves with the Schedule's spring, by dragging, wheel, touchpad
  and arrow keys, and always comes to rest on an episode. Size, darkness and place of a card follow
  its distance from the middle, so nothing is animated apart from that. When the episode is over it
  glides on by one. With reduced motion it jumps. Nothing else on the page moves: the bar and the
  buttons keep their place when they have nothing to show, and the line with the episode fades (`FAST`).
- **The picture behind Now Playing**: crossfades over 500 ms when another episode comes to the
  middle; with reduced motion it is replaced at once.
- **Countdown to the next episode** (NP-01): the accent bar under the carousel fills evenly over
  10 s, drawn from the time the countdown started, so drawing it again never restarts it. Frames are
  asked for only while it runs. With reduced motion the bar moves on with the seconds.
- **Status strip**: the old message fades out and the new one fades in (`FAST`), with a 2 px rise
  for higher-priority messages. The progress percentage text doesn't animate.
- The sidebar collapse already animates and stays as it is.

### 4.10 Anime page (MEDIA-12) (★★, M)

- **Show more / Show less**: animate the height (`COLLAPSE`) with an edge fade at the clamp line
  (`with_edge_fade`), so the cut-off text dissolves instead of being sliced.
- **Episode pager**: the outgoing page glides out while the incoming page glides in over the
  full grid width, clipped to the grid, with the Schedule's critically damped spring at twice its
  speed (`GLIDE_SPRING`: ~0.4 s to rest, 13 pages a second on a held key), keeping velocity on
  repeated presses and gliding evenly on held Left/Right arrow keys. Jumps across several pages
  (chips, minimap, First/Last, Up next, Go to episode) glide one page width straight to the
  target page. Opening an anime, progress-driven page changes and reduced motion snap with no
  movement. While gliding, only two pages are built (one at rest), cards do
  not react to the pointer, and the grid holds the taller of the two heights until at rest.
- **Go to episode** smooth-scrolls to the card, then flashes it (the flash exists already).
- Optional (★, M): subtle **banner parallax**, where the banner scrolls at 0.6× and dims as the
  page scrolls. It looks great on anime art, but the anime page view has to re-render on every
  scroll, so measure it first. Off with reduced motion.

### 4.11 Lists and grids (★, M)

- **First-load entrance** on Home and on a collection's first paint after startup: cards fade
  and rise 4 px with a 16 ms stagger, capped at the first 10 items (~470 ms total, #366). **Never** on
  filter, sort or search changes. Those swap instantly, or crossfade the container over `FAST`,
  because they happen dozens of times per session.
- Grouped tables: group headers collapse with `COLLAPSE`.
- Reorder animations (FLIP) for sorting: **not proposed**. gpui has no layout-transition hook,
  and the measuring cost is too high for 1000 items.

### 4.12 Torrents and Auto-download (★, S)

- Row check toggles and "Marked N torrents" fade over `MICRO`.
- New feed items (TOR-02 "new episode" rows) fade their highlight in after a refresh instead of
  appearing already tinted.
- Column drag (`table.rs` / `torrents/feed.rs`, already `on_drag_move`): the drop indicator slides
  between columns, and the dragged header shows at 70 % opacity.

---

## 5. Gestures (functional motion)

Only desktop gestures that are native on Windows and Linux. Each one keeps a keyboard or mouse
equivalent; a gesture is never the only way to do something.

| # | Gesture | Action | Feedback | Notes |
|---|---|---|---|---|
| G1 | Two-finger horizontal swipe (touchpad) | Back / Forward | A round chevron follows the finger from the window edge, rubber-banded (`x' = x·0.5`), and fills when past the threshold (~100 px or a fast fling). Release commits with a spring; otherwise it springs back. | Edge and Chrome do this on Windows. Ignored when the pointer is over a horizontally scrollable area or while a vertical pan is in progress (decided once, on the first 8 px of travel). Uses `ScrollWheelEvent.touch_phase` + Pixels. **Spike S-2:** confirm Windows DM sends horizontal pans with phases over an area that doesn't scroll horizontally. |
| G2 | Pinch (touchpad) / Ctrl+wheel (mouse) | Card density on collections (S/M/L card width) and episode columns (3 ↔ 5) | Live scale preview while pinching. The grid snaps to the nearest step with a spring on release, and a small "Cards: Large" hint appears in the status strip. | Persisted per view, like List/Cards. Ctrl+= / Ctrl+- are already +1/-1 episode (LIST-06), so **no** keyboard zoom here. Ctrl+wheel needs a check against UI-18 (rem size). |
| G3 | Mouse back / forward buttons | Back / Forward | The same directional page enter as §4.4 | Already bound; gains the animation for free. |
| G4 | Drag the sidebar edge | Resize the sidebar, snapping to collapsed below ~120 px | The width follows the pointer directly (no easing while dragging). On release it settles to a snap point with `Spring`. | UI-01 says "resizable", but I found no drag handle in `shell.rs` / `sidebar.rs`. Confirm whether this is wanted. |
| G5 | Rubber-band (marquee) select in card grids | Multi-select (Decisions 14 extended) | A translucent accent rectangle; cards inside get the selected wash live. Shift adds to the selection. | Standard file-manager behaviour that fits the selection model, but it is a **product change**: it needs a Decisions entry. Starts only on empty grid space, so it can't conflict with a card click. |

Not proposed: pull-to-refresh and overscroll bounce (not native on Windows; F5 exists), swiping
between episode pages (it would fight G1 over the same gesture; the pager and keys are enough),
long-press (touch-only), drag anime onto the sidebar (NAV-13 SKIP), and middle or double click
actions (Decisions 14).

---

## 6. Decisions (product owner, 2026-10-21: "everything")

1. **Hover speed**: asymmetric shared tokens everywhere (140 ms in, 260 ms out). The episode cards
   move onto the shared tokens too; the `ZOOM` art growth stays.
2. **G4 sidebar drag-resize**: in, with snap-to-collapse.
3. **G5 marquee select**: in. It needs a Decisions 14 amendment in `docs/FEATURES.md` in the same
   PR.
4. **Banner parallax (§4.10)**: in, if the measurement in §3.5 allows it. Off with reduced
   motion.
5. **First-load stagger (§4.11)**: in, limited to Home and a collection's first paint after
   startup.

This spec is the motion part of the wider UI/UX overhaul in [UX.md](UX.md), which sets the order
of the work.

## 7. Phasing (one issue per PR, merged in order)

Hot files: `shell.rs`, `crates/ui/src/anime.rs`, `pages/mod.rs` and `anime_episodes.rs`. PRs
that touch the same hot file go in sequence, not stacked (AGENTS.md workflow rule 2).

**Phase 0: foundation (not user-visible)**

1. `motion`: semantic tokens, asymmetric hover, `Spring`, `Presence` + unit tests. (M)
2. Measure hover-fade frame cost on the heaviest pages, pick the §3.5 strategy and write it down
   here. (S)
3. Spike S-1 (wheel interception) and spike S-2 (horizontal touchpad phases on Windows). (S)

**Phase 1: the quick, high-value wins**

4. Press states + hover fades in the shared widgets (button, tabs, menu rows, toggle). (M) §4.1
5. Exit animations: menus, palette, dialog, date picker, selects via `Presence`. (M) §4.2–4.3
6. Tab indicator slide. (S) §4.5
7. Image fade-in for freshly decoded posters / banners / stills. (S) §4.6

**Phase 2: navigation and space**

8. Directional page enter + scroll restore on Back/Forward + re-click to top. (M) §4.4
9. Smooth scrolling (wheel + code-driven). (M) §3.4, depends on S-1
10. Now Playing bar slide/grow + status strip crossfade. (S) §4.9
11. Show more height animation with edge fade, episode pager transition, go-to-episode smooth
    scroll. (M) §4.10

**Phase 3: feedback and cards**

12. Card and row hover fades, reveal fades, cover zoom (uses the §3.5 result). (M) §4.1
13. Edit / sync feedback: progress ease, value pulse, sync icon crossfade, checkbox tick. (M) §4.7
14. Hover preview fade + warm handoff. (S) §4.8
15. Skeletons for card grid / anime header / episode grid. (M) §4.6

**Phase 4: gestures**

16. G1 swipe Back/Forward. (M, depends on S-2)
17. G2 pinch / Ctrl+wheel density. (M)
18. G4 sidebar drag-resize, G5 marquee select. (M each)

## 8. Verification

- **Unit tests** (headless, in `seiton-ui`): token table, `Spring` settling and continuity,
  `Presence` transitions (including retargeting during an exit), the smooth-scroll accumulator,
  and the gesture recognizer state machine (direction lock, thresholds, fling).
- **"At rest" test**: after an interaction, the window stops requesting frames once every
  animation is done.
- **Reduced motion**: every new animation snaps to its end state with UI-19 set to On
  (Settings > Appearance > Reduce motion). Each PR's "How to test" names this.
- **Budgets**: cold start and RSS are unchanged (no new startup work), and the release exe size
  is unchanged (no new dependencies).
- **Manual checks**: each PR's "How to test" lists the exact page > control path. Headless
  screenshots (Xvfb) can't show motion, so test timing by hand on Windows with both a mouse wheel
  and a precision touchpad.

## 9. Implementation status (2026-10-22)

Landed with UX.md in one PR. Differences from the catalogue above:

- **4.9 Now Playing bar**: it slides and fades up into place; its height doesn't grow and it has
  no exit animation yet (the card above it resizes in one step).
- **4.10 Show more**: the text fades between its clamped and full forms instead of animating
  its height.
- **4.10 Go to episode** glides to the top of the episode grid, then flashes the card; it
  doesn't target the card's own row.
- **G1 swipe**: the chevron follows the fingers and commits past 100 px, but disappears on
  release instead of springing back. Needs a Windows precision touchpad to verify (spike S-2).
- **G2 card size**: three steps (small, medium, large) that snap per wheel notch or 20 % of a
  pinch, without a live scale preview.
- **G5 marquee**: no auto-scroll when the rectangle reaches the list's edge.
- **4.1 card reveals** (Play pill, checkbox, steppers, New) pop on hover again. A fade
  re-renders the whole page every frame for each card the pointer crosses, which made sweeping
  over a grid stutter. Hover fades stay on buttons, menu rows and episode cards, and a hover
  change redraws only its own view instead of the whole window.
- **4.8 warm handoff** waits 160 ms instead of opening at once, so sweeping across a grid
  doesn't open a preview on every card it crosses.
- **4.4 sidebar indicator** snaps to where the selected row was really laid out. At
  fractional display scales (125 %, 150 %) gpui rounds each row and gap to device pixels, so
  computed positions drifted a pixel per row below the top.
- **Not done:** menus opening from their anchor side (4.2), the sliding highlight in selects
  and the palette (4.2), grouped table headers collapsing (4.11), and the torrent row fades and
  column drop indicator (4.12).
