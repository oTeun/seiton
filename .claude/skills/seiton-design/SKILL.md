---
name: seiton-design
description: Seiton's own design rules, taken from UI the product owner approved or rejected. Use before adding, changing, redesigning or reviewing anything visible in the Seiton app (pages, cards, headers, menus, dialogs, toasts, settings, UI text). Not for backend or logic-only work.
---

# Seiton design

Look at every image in `keep/` and `avoid/` before you start. Take the pattern from an image, not
its page: the content may have changed since. Tokens and code rules are in `AGENTS.md`; click,
selection and save behaviour is in `docs/FEATURES.md`, "Decisions".

## Avoid

- **Explanatory text.** No how-to hints, subtext under settings, or long toasts. A string is a
  label, data, or a state of one to three words.
- **An extra line for one small thing.** `avoid/refresh-on-own-line.png`: the refresh pill got its
  own row, and the header looked cluttered. `keep/list-toolbar.png` shows the shared toolbar:
  search, filters and view controls in one row.
- **Status nobody acts on.** Remove a widget that only reports that things are normal or idle.
  Don't shrink it or fold it away.
- **The same thing twice.** One place per action and per fact on a screen.
- **A reason behind a hover.** `avoid/reason-in-tooltip.png`: the notice said "not running" and hid
  the port that was in use in a tooltip, which floated over the notice itself. Put the reason in
  the line.
- **A setting instead of a decision.** Pick the good default. Existing settings only go when the
  product owner says so.
- **Seams.** Glow, gradients and dividers must not leave a line or a cut where the sidebar, the
  titlebar and the content panel meet. Dividers inside a panel must still be visible.
- **All-caps section labels.** Use sentence case (`section_title`, `menu_heading`).

## Do

- **Start by removing.** For each element, ask what the user loses without it. If nothing, cut it.
- **One control row.** `keep/torrents-header.png`: state on the left, controls on the right, one
  filled button, and the details behind a chevron.
- **Data first in cards.** `keep/statistics-cards.png`: quiet label, large number, one short muted
  fact. Cards share edges and gaps.
- **Common action visible, the rest folded.** `keep/my-list-card.png`: status, score and progress
  are direct; everything rare is under "More options".
- **Let the art carry the colour.** Surfaces stay near the background. The accent is for progress,
  selection, links and switches.
- **Use a symbol when the data is a symbol.** Smiley scores are coloured smiley icons, not words.
- **Build from `seiton_ui`** (`page_header`, `notice`, `tabs`, `button`, `menu`) before drawing
  something new. Icons come from `seiton_ui::icons`; draw a missing one in the same linear style.

## Before you hand it over

1. Render the real app with `scripts/ui_snapshots.sh`, using a profile with data in it. Check
   1320 x 880 and 900 x 600.
2. Compare the render with `keep/` and `avoid/`. Zoom in on edges, corners and seams.
3. Read every string you added, and cut or shorten it.
4. Show before and after. If a change can't be seen in the pair, say so or drop it.

## Changing this skill

Add a rule only after the product owner rejects or approves something in a real render, and add a
crop of that one pattern. Don't add general design advice, and don't rewrite rules on your own.
