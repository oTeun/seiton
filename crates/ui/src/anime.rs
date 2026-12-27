//! One anime card, row and details tile for every page (#109), and the hover preview they
//! share (#110, SEAS-04). Each takes plain data that the page builds from its state and
//! returns a styled element; the app attaches the click rules (#104) and fills the slots
//! (Play pill, checkbox, steppers, row cells) with its own listeners. No app logic here.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AnyView, App, AppContext as _, Bounds, Context, Div, ElementId, Empty, EmptyView,
    Hsla, ImageSource, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, anchored, canvas,
    div, linear_color_stop, linear_gradient, point, prelude::FluentBuilder as _, px,
};
use seiton_core::preview::Preview;
use seiton_core::{AnimeId, ListGroup, ScoreFormat};

use crate::cut_text::cut_text;
use crate::focus::ring;
use crate::frost::frosted;
use crate::hover::blend;
use crate::icons::{Icon, icon};
use crate::poster::poster;
use crate::score::score_text;
use crate::theme::{Theme, grey, hairline, ink, layout, wash};
use crate::typography::ui_size;

/// Builds the hover preview when the tooltip opens, so nothing is computed for cards the
/// pointer never rests on. `None` hides it (a context menu is open, a drag is running).
pub type PreviewFn = Rc<dyn Fn(&mut App) -> Option<Preview>>;

/// Cover width of a card on the collection pages.
pub const CARD_W: f32 = 140.0;
/// Cover width in table rows.
pub const ROW_THUMB_W: f32 = 30.0;
/// Height of a table row: the cover, the title and a second line.
pub const ROW_H: f32 = 60.0;
/// Least width of a details tile (a line's tiles share its width), and the width of its cover.
pub const DETAILS_W: f32 = 360.0;
pub const DETAILS_POSTER_W: f32 = 84.0;
/// Width of the checkbox column of a row.
pub const CHECK_W: f32 = 28.0;

/// Card height for a cover `width` wide: cover, two title lines, the caption and gaps.
pub fn card_height(width: f32) -> f32 {
    width * 1.5 + 7.0 + 34.0 + 4.0 + 17.0
}

/// A progress bar's parts as shares of its length (LIST-11): watched, aired and the
/// stretches whose files are in the library.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProgressModel {
    pub watched: f32,
    pub aired: f32,
    pub available: Vec<(f32, f32)>,
    /// "3 / 12".
    pub label: SharedString,
}

/// Selection and focus state shared by cards, rows and details tiles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ItemState {
    /// Highlighted: in the selection, or the item a menu or the keyboard acts on.
    pub selected: bool,
    /// In the multi-selection (the checkbox is ticked).
    pub checked: bool,
    /// The collection has a selection, so checkboxes stay visible.
    pub selecting: bool,
    /// The keyboard focus is here (#104): a ring.
    pub focused: bool,
}

/// What a card shows (LIST-04, SRCH-03, SEAS-04, NP-11, AIR-05).
#[derive(Clone)]
pub struct AnimeCardModel {
    pub id: AnimeId,
    /// Element id prefix, unique on the page ("card", "home-shelf").
    pub key: &'static str,
    pub title: SharedString,
    pub poster: Option<ImageSource>,
    /// "TV · 84%" under the title.
    pub caption: SharedString,
    /// The list status shown on the cover's foot.
    pub list: Option<ListGroup>,
    pub progress: Option<ProgressModel>,
    /// The user's score (0-100) and the format to show it in: the badge top-left (LIST-04).
    pub score: Option<(ScoreFormat, u8)>,
    /// The next episode is on disk: the Play pill on hover.
    pub new: bool,
    /// The next episode arrived recently: the "New" badge (UX.md D3).
    pub fresh: bool,
    /// mpv is playing this anime.
    pub playing: bool,
    /// A change waits in the sync queue (a grey cloud, never a warning).
    pub waiting: bool,
    /// 0..1: the progress number shows the accent right after an edit (MOTION.md 4.7).
    pub flash: f32,
    pub state: ItemState,
    /// Cover width; the card is as wide.
    pub width: f32,
}

/// Interactive parts of a card that the app wires up.
#[derive(Default)]
pub struct CardSlots {
    /// An always-visible episode button in the Anime List, a hover pill elsewhere.
    pub play: Option<AnyElement>,
    pub always_show_play: bool,
    /// The selection checkbox, top-right.
    pub check: Option<AnyElement>,
    /// Buttons on the right of the progress foot (episode -/+), shown on hover.
    pub steps: Option<AnyElement>,
    pub preview: Option<PreviewFn>,
}

/// What a table row shows before the page's own cells.
#[derive(Clone)]
pub struct AnimeRowModel {
    pub id: AnimeId,
    pub key: &'static str,
    pub title: SharedString,
    pub poster: Option<ImageSource>,
    pub playing: bool,
    pub state: ItemState,
    /// Row padding left and right (the page margin).
    pub pad_left: f32,
    pub pad_right: f32,
    pub height: f32,
}

/// Interactive and page-specific parts of a row.
#[derive(Default)]
pub struct RowSlots {
    pub check: Option<AnyElement>,
    /// The line under the title.
    pub subline: Option<AnyElement>,
    /// After the title (the Play pill).
    pub trailing: Option<AnyElement>,
    /// The page's cells, in column order.
    pub cells: Vec<AnyElement>,
    /// The preview on the cover; the row itself already shows the facts.
    pub preview: Option<PreviewFn>,
    /// The title's own tooltip (full title, other titles, notes: LIST-17).
    pub title_tip: Option<SharedString>,
}

/// The wide details tile (SEAS-04): cover, title, facts, synopsis, genres and studio.
#[derive(Clone)]
pub struct AnimeDetailsModel {
    pub id: AnimeId,
    pub key: &'static str,
    pub title: SharedString,
    pub poster: Option<ImageSource>,
    /// "84% · 412k" beside the title.
    pub score: Option<SharedString>,
    /// "TV · 12 eps · Ep 10 · Fri".
    pub meta: SharedString,
    /// Plain text; the tile cuts it to two lines.
    pub synopsis: SharedString,
    /// "Action, Drama · Wit Studio".
    pub foot: SharedString,
    pub list: Option<ListGroup>,
    pub state: ItemState,
}

/// The dot colour of a list status; `on_cover` is the dark strip over a poster.
pub fn group_color(theme: &Theme, group: ListGroup, on_cover: bool) -> Hsla {
    match group {
        ListGroup::Watching => theme.accent,
        ListGroup::Completed => theme.success,
        ListGroup::Dropped => theme.danger,
        ListGroup::Paused | ListGroup::Planning if on_cover => grey(190),
        ListGroup::Paused | ListGroup::Planning => theme.text_faint,
    }
}

/// A list status dot; Planning is a ring.
pub fn status_dot(theme: &Theme, group: ListGroup, on_cover: bool) -> Div {
    let dot = div().flex_none().size(px(7.0)).rounded_full();
    match group {
        ListGroup::Planning => dot
            .border_1()
            .border_color(group_color(theme, group, on_cover)),
        _ => dot.bg(group_color(theme, group, on_cover)),
    }
}

/// A 15 px checkbox: `on` fills it with the accent and a check, `partial` with a dash.
pub fn checkbox(theme: &Theme, on: bool, partial: bool) -> Div {
    div()
        .size(px(15.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(layout::RADIUS_SM))
        .border_1()
        .cursor_pointer()
        .map(|el| {
            if on || partial {
                el.bg(theme.accent_strong)
                    .border_color(theme.accent_strong)
                    .child(
                        icon(if on { Icon::Check } else { Icon::Minus })
                            .size(px(11.0))
                            .text_color(theme.on_accent),
                    )
            } else {
                el.border_color(theme.border_strong)
            }
        })
}

/// "Play N" pill (LIST-12): the next episode is in the library. The caller adds the click.
pub fn play_pill(theme: &Theme, next: u32) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .px(px(9.0))
        .py(px(4.0))
        .rounded_full()
        .border_1()
        .border_color(theme.border_strong)
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.text_muted)
        .cursor_pointer()
        .hover(|s| s.bg(theme.accent.opacity(0.14)).text_color(theme.text))
        // Quiet: a table of these must not read as a column of primary buttons.
        // Glyph inherits the pill's text colour so hover brightens both (#348).
        .child(icon(Icon::Play).size(px(10.0)))
        .child(format!("Play {next}"))
}

/// Compact play control over poster art. The tint of its outline marks a recent arrival.
pub fn episode_button(theme: &Theme, next: u32, fresh: bool) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout::SPACE_XS))
        .px(px(6.0))
        .py(px(layout::SPACE_2XS))
        .rounded(px(6.0))
        .border_1()
        .border_color(if fresh {
            theme.accent
        } else {
            grey(255).opacity(0.26)
        })
        .bg(grey(10).opacity(0.76))
        .text_color(grey(255))
        .text_size(ui_size(layout::TEXT_SMALL))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|s| s.bg(grey(10).opacity(0.95)).border_color(grey(255)))
        .child(icon(Icon::Play).size(px(13.0)).text_color(grey(255)))
        .child(format!("E{next}"))
}

/// LIST-12: the now-playing mark over a poster's top-left corner.
pub fn playing_badge(theme: &Theme) -> Div {
    div()
        .absolute()
        .top(px(6.0))
        .left(px(6.0))
        .size(px(22.0))
        .rounded_full()
        .bg(theme.accent_strong)
        .border_1()
        .border_color(ink(0.2))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(Icon::Play).size(px(11.0)).text_color(theme.on_accent))
}

/// The user's score on a cover, in their own format: a star and the number, or the smiley.
/// `None` without a score.
fn score_badge(theme: &Theme, format: ScoreFormat, score: u8) -> Option<Div> {
    let label = format.badge(score)?;
    Some(
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_XS))
            .px(px(layout::SPACE_XS_SM))
            .py(px(layout::SPACE_2XS))
            .rounded(px(layout::SPACE_XS_SM))
            .bg(grey(10).opacity(0.76))
            .text_color(grey(255))
            .text_size(ui_size(layout::TEXT_TINY))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .font_features(crate::typography::tabular())
            .map(|el| match crate::score::cover_face(theme, &label) {
                Some(face) => el.child(face),
                None => el
                    .child(icon(Icon::Star).size(px(11.0)).text_color(grey(255)))
                    .child(label),
            }),
    )
}

/// LIST-11 progress bar: filled = watched, outlined = in the library, grey = aired (the
/// same legend as the anime page's episode strip). The watched fill eases after an edit
/// (MOTION.md 4.7); `id` keys it.
pub fn progress_bar(theme: &Theme, id: impl Into<ElementId>, p: &ProgressModel) -> Div {
    let mut bar = div()
        .flex_1()
        .h(px(5.0))
        .rounded_full()
        .bg(ink(0.08))
        .relative()
        .overflow_hidden();
    if p.aired > 0.0 {
        bar = bar.child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .h_full()
                .w(gpui::relative(p.aired.min(1.0)))
                // Carries the pill's corners itself (see `clip`).
                .rounded_full()
                .bg(ink(0.10)),
        );
    }
    for &(a, b) in &p.available {
        bar = bar.child(
            div()
                .absolute()
                .top_0()
                .h_full()
                .left(gpui::relative(a))
                .w(gpui::relative((b - a).max(0.0)))
                .rounded(px(1.0))
                .border_1()
                .border_color(theme.accent.opacity(0.45)),
        );
    }
    bar.child(crate::eased::eased_fill(id, p.watched, theme.accent))
}

fn item_id(key: &'static str, id: AnimeId) -> ElementId {
    ElementId::NamedInteger(key.into(), id.0 as u64)
}

/// Show the hover preview built by `preview` (#110) beside `el` (UX.md N5): right of it,
/// or left when there is no room, aligned to its top; never over it. Moving from one item
/// to the next while a preview shows opens the next one after a short pause (MOTION.md 4.8).
pub fn with_preview(el: Stateful<Div>, preview: Option<PreviewFn>) -> Stateful<Div> {
    let Some(build) = preview else {
        return el;
    };
    // Where `el` was laid out this frame, for the preview to sit beside.
    let at: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::new(Cell::new(None));
    let record = at.clone();
    let warm = PREVIEW_SEEN.with(|seen| {
        seen.get()
            .is_some_and(|t| t.elapsed() < Duration::from_millis(WARM_MS))
    });
    el.child(
        canvas(
            move |bounds, _, _| record.set(Some(bounds)),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0(),
    )
    .tooltip(move |_, cx| preview_view(&build, at.get(), cx))
    .when(warm, |el| {
        el.tooltip_show_delay(Duration::from_millis(WARM_DELAY_MS))
    })
}

/// How long after a preview was last drawn the next one opens with the short delay.
const WARM_MS: u64 = 450;
/// The short delay: long enough that sweeping the pointer across a grid does not open (and
/// redraw the window for) a preview on every card it crosses, short enough to feel instant
/// when you stop on one.
const WARM_DELAY_MS: u64 = 160;
/// Gap between an item and its preview.
const PREVIEW_GAP: f32 = 10.0;
const PREVIEW_W: f32 = 280.0;

thread_local! {
    /// When a preview was last drawn (the warm handoff).
    static PREVIEW_SEEN: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn preview_view(build: &PreviewFn, anchor: Option<Bounds<Pixels>>, cx: &mut App) -> AnyView {
    match build(cx) {
        Some(p) => cx.new(|_| AnimePreview(p, anchor)).into(),
        None => cx.new(|_| EmptyView).into(),
    }
}

/// The cloud of an unsent change, after a caption.
fn waiting_icon(theme: &Theme) -> impl IntoElement {
    icon(Icon::Cloud)
        .size(px(12.0))
        .flex_none()
        .text_color(theme.text_muted)
}

/// A poster card: the cover with the list status and progress over its foot, the "New"
/// badge (Play pill on hover) and the checkbox, then two title lines and the caption.
pub fn anime_card(theme: &Theme, m: &AnimeCardModel, slots: CardSlots) -> Stateful<Div> {
    let w = m.width;
    let group = SharedString::from(format!("{}-card", m.key));
    let foot = (m.list.is_some() || m.progress.is_some()).then(|| {
        let label = m.progress.as_ref().map(|p| p.label.clone());
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .px(px(8.0))
            .pt(px(18.0))
            .pb(px(7.0))
            .bg(linear_gradient(
                180.0,
                linear_color_stop(grey(0).opacity(0.0), 0.0),
                linear_color_stop(grey(0).opacity(0.78), 0.45),
            ))
            .child(
                div()
                    .h(px(20.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(ui_size(layout::TEXT_TINY))
                    .text_color(grey(255))
                    .when_some(m.list, |el, g| {
                        el.child(status_dot(theme, g, true)).child(
                            div()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .truncate()
                                .child(g.name()),
                        )
                    })
                    .child(div().flex_1())
                    .when_some(label, |el, l| {
                        el.child(
                            div()
                                .flex_none()
                                .font_features(crate::typography::tabular())
                                .text_color(blend(grey(255), theme.accent, m.flash))
                                .child(l),
                        )
                    })
                    .when_some(slots.steps, |el, steps| {
                        el.child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_none()
                                .gap(px(2.0))
                                .opacity(0.0)
                                .group_hover(group.clone(), |s| s.opacity(1.0))
                                .child(steps),
                        )
                    }),
            )
            .when_some(m.progress.as_ref(), |el, p| {
                el.child(div().flex().flex_row().child(progress_bar(
                    theme,
                    item_id("card-progress", m.id),
                    p,
                )))
            })
    });
    let new_badge = (m.fresh && !m.playing && !slots.always_show_play).then(|| {
        div()
            .absolute()
            .top(px(7.0))
            .left(px(7.0))
            .px(px(7.0))
            .rounded_full()
            .bg(theme.accent_strong)
            .text_color(theme.on_accent)
            .text_size(ui_size(layout::TEXT_TINY))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .group_hover(group.clone(), |s| s.opacity(0.0))
            .child("New")
    });
    // LIST-12: keep Play visible on the Anime List even before hovering.
    let play = slots.play.filter(|_| m.new && !m.playing).map(|p| {
        div()
            .absolute()
            .top(px(6.0))
            .left(px(6.0))
            .when(!slots.always_show_play, |el| {
                el.rounded_full()
                    .bg(theme.float_bg())
                    .opacity(0.0)
                    .group_hover(group.clone(), |s| s.opacity(1.0))
            })
            .child(p)
    });
    // Below the playing mark while that has the corner; "New" and Play never apply to a
    // completed anime.
    let score = m
        .score
        .and_then(|(format, score)| score_badge(theme, format, score))
        .map(|el| {
            el.absolute()
                .top(px(if m.playing { 34.0 } else { 6.0 }))
                .left(px(6.0))
        });
    let check = slots.check.map(|c| {
        div()
            .absolute()
            .top(px(8.0))
            .right(px(8.0))
            .opacity(if m.state.selecting { 1.0 } else { 0.0 })
            .group_hover(group.clone(), |s| s.opacity(1.0))
            .child(c)
    });
    let cover = poster(theme, item_id("poster", m.id), m.poster.clone(), w)
        .children(foot)
        .when(m.playing, |el| el.child(playing_badge(theme)))
        .children(score)
        .children(new_badge)
        .children(play)
        .children(check)
        // Selected: the check (shown while selecting), an accent hairline and a light wash;
        // never a fill the title has to fight (UX.md R2).
        .when(m.state.selected, |el| {
            el.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .rounded(px((w * 0.06).clamp(4.0, 10.0)))
                    .border_1()
                    .border_color(theme.accent)
                    .bg(theme.accent.opacity(0.14)),
            )
        });
    let radius = (w * 0.06).clamp(4.0, 10.0);
    // Keyboard focus: a 2 px accent outline 2 px outside the cover (the cover clips).
    let focus = m.state.focused.then(|| {
        div()
            .absolute()
            .top(px(-4.0))
            .left(px(-4.0))
            .w(px(w + 8.0))
            .h(px(w / crate::poster::ASPECT + 8.0))
            .rounded(px(radius + 4.0))
            .border_2()
            .border_color(theme.focus_ring())
    });
    let card = div()
        .id(item_id(m.key, m.id))
        .group(group)
        .relative()
        .w(px(w))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .rounded(px(layout::PANEL_RADIUS))
        .cursor_pointer()
        .children(focus)
        .child(cover)
        .child(
            div()
                .text_size(ui_size(layout::TEXT_BODY))
                .font_weight(gpui::FontWeight::MEDIUM)
                .line_height(ui_size(17.0))
                // At most two lines, cut with an ellipsis. The caption follows the title
                // directly so the two read as one block; [`card_height`] still reserves
                // both lines, so the grid rows keep their height.
                .max_h(ui_size(34.0))
                .overflow_hidden()
                .line_clamp(2)
                .text_ellipsis()
                .when(m.playing, |el| el.text_color(theme.accent))
                .child(m.title.clone()),
        )
        .child(
            div()
                .mt(px(-4.0))
                .h(ui_size(17.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_faint)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(score_text(theme, m.caption.clone())),
                )
                .when(m.waiting, |el| el.child(waiting_icon(theme))),
        );
    with_preview(card, slots.preview)
}

/// A table row's fixed lead (checkbox, cover, title and second line) followed by the
/// page's cells.
pub fn anime_row(theme: &Theme, m: &AnimeRowModel, slots: RowSlots) -> Stateful<Div> {
    let thumb = poster(theme, item_id("thumb", m.id), m.poster.clone(), ROW_THUMB_W).when(
        m.playing,
        |el| {
            el.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui::black().opacity(0.45))
                    .child(icon(Icon::Play).size(px(11.0)).text_color(gpui::white())),
            )
        },
    );
    let thumb = with_preview(
        div()
            .id(item_id("thumb-hover", m.id))
            .flex_none()
            .child(thumb),
        slots.preview,
    );
    // Rows outside a collection have no checkbox column.
    let check = slots.check.map(|c| {
        div()
            .w(px(CHECK_W))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .opacity(if m.state.selecting { 1.0 } else { 0.0 })
            .group_hover("anime-row", |s| s.opacity(1.0))
            .child(c)
    });
    let title = div()
        .id(item_id("title", m.id))
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(
            div()
                .truncate()
                .font_weight(gpui::FontWeight::MEDIUM)
                .when(m.playing, |el| el.text_color(theme.accent))
                // A `title_tip` starts with the whole title.
                .child(if slots.title_tip.is_some() {
                    m.title.clone().into_any_element()
                } else {
                    cut_text(m.title.clone()).into_any_element()
                }),
        )
        .children(slots.subline)
        .when_some(slots.title_tip, |el, tip| {
            el.tooltip(crate::dialog::text_tooltip(tip))
        });
    let focus = ring(theme, true);
    div()
        .id(item_id(m.key, m.id))
        .group("anime-row")
        .w_full()
        .h(px(m.height))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(24.0))
        .pl(px(m.pad_left))
        .pr(px(m.pad_right))
        .border_b_1()
        .border_color(hairline(0.035))
        .text_size(ui_size(layout::TEXT_BODY))
        .cursor_pointer()
        .when(m.state.selected, |el| el.bg(theme.selected_bg()))
        .when(!m.state.selected, |el| el.hover(|s| s.bg(wash(0.04))))
        .when(m.state.focused, |el| el.shadow(focus))
        .children(check)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(14.0))
                .child(thumb)
                .child(title)
                .children(slots.trailing),
        )
        .children(slots.cells)
}

/// The wide details tile (SEAS-04, Browse's Details view).
pub fn anime_details(
    theme: &Theme,
    m: &AnimeDetailsModel,
    width: f32,
    check: Option<AnyElement>,
    preview: Option<PreviewFn>,
) -> Stateful<Div> {
    let group = SharedString::from(format!("{}-details", m.key));
    let mut top = div()
        .flex()
        .flex_row()
        .items_start()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(ui_size(layout::TEXT_BODY))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .line_height(ui_size(17.0))
                .max_h(ui_size(34.0))
                .line_clamp(2)
                .text_ellipsis()
                .child(cut_text(m.title.clone())),
        );
    if let Some(score) = m.score.clone() {
        top = top.child(
            div()
                .flex_none()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .child(score),
        );
    }
    if let Some(c) = check {
        top = top.child(
            div()
                .flex_none()
                .opacity(if m.state.selecting { 1.0 } else { 0.0 })
                .group_hover(group.clone(), |s| s.opacity(1.0))
                .child(c),
        );
    }
    let mut body = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(top)
        .child(
            div()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .truncate()
                .child(cut_text(m.meta.clone())),
        );
    if !m.synopsis.is_empty() {
        body = body.child(
            div()
                .text_size(ui_size(layout::TEXT_SMALL))
                .line_height(ui_size(18.0))
                .max_h(ui_size(36.0))
                .overflow_hidden()
                .line_clamp(2)
                .text_ellipsis()
                .text_color(theme.text_faint)
                // One paragraph, so the clamp counts wrapped lines only.
                .child(
                    cut_text(m.synopsis.split_whitespace().collect::<Vec<_>>().join(" "))
                        .tip(m.synopsis.clone()),
                ),
        );
    }
    body = body.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child(cut_text(m.foot.clone())),
            )
            .when_some(m.list, |el, g| {
                el.child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .pl(px(7.0))
                        .pr(px(8.0))
                        .py(px(1.0))
                        .rounded_full()
                        .bg(ink(0.04))
                        .border_1()
                        .border_color(theme.border_strong)
                        .text_size(ui_size(layout::TEXT_TINY))
                        .child(status_dot(theme, g, false))
                        .child(g.name()),
                )
            }),
    );
    let cover = with_preview(
        div()
            .id(item_id("details-cover", m.id))
            .flex_none()
            .child(poster(
                theme,
                item_id("details-poster", m.id),
                m.poster.clone(),
                DETAILS_POSTER_W,
            )),
        preview,
    );
    let selected = m.state.selected;
    let focus = ring(theme, false);
    div()
        .id(item_id(m.key, m.id))
        .group(group)
        .w(px(width))
        .flex_none()
        .flex()
        .flex_row()
        .gap(px(18.0))
        .p(px(14.0))
        .rounded(px(layout::PANEL_RADIUS))
        .border_1()
        .cursor_pointer()
        .border_color(if selected {
            theme.accent.opacity(0.45)
        } else {
            theme.border
        })
        .bg(if selected {
            theme.accent_wash
        } else {
            theme.surface_card
        })
        .when(!selected, |el| {
            el.hover(|s| s.border_color(theme.border_strong))
        })
        .when(m.state.focused, |el| el.shadow(focus))
        .child(cover)
        .child(body)
}

/// The hover preview of an anime (#110): title, alternative title and labelled rows.
pub struct AnimePreview(pub Preview, pub Option<Bounds<Pixels>>);

impl Render for AnimePreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A preview already showing makes way for the menu, like `TextTooltip`.
        if crate::focus::menu_open(cx) {
            return Empty.into_any_element();
        }
        PREVIEW_SEEN.with(|seen| seen.set(Some(Instant::now())));
        let theme = Theme::of(cx);
        let p = &self.0;
        let mut rows = div().flex().flex_col().gap(px(3.0));
        for (k, v) in &p.rows {
            rows = rows.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(64.0))
                            .flex_none()
                            .text_color(theme.text_faint)
                            .child(*k),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(theme.text)
                            .child(score_text(theme, v.clone())),
                    ),
            );
        }
        let card = div()
            .w(px(PREVIEW_W))
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(7.0))
            .rounded(px(layout::CARD_RADIUS))
            .border_1()
            .border_color(theme.border_strong)
            // Text over posters: nearly solid, unlike the menus, and lifted off the art.
            .bg(theme.surface_overlay.opacity(0.97))
            .shadow(theme.float_shadow())
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_muted)
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(SharedString::from(p.title.clone())),
            )
            .when_some(p.alt.clone(), |el, alt| {
                el.child(
                    div()
                        .mt(px(-5.0))
                        .text_color(theme.text_faint)
                        .child(SharedString::from(alt)),
                )
            })
            .child(rows);
        let card = crate::motion::fade_base(
            "anime-preview-in",
            div().child(frosted(layout::CARD_RADIUS, card)),
        );
        let Some(item) = self.1 else {
            return card.into_any_element();
        };
        // Beside the item, aligned to its top; flipped left when the right has no room.
        let right = item.right() + px(PREVIEW_GAP);
        let x = if right + px(PREVIEW_W) > window.viewport_size().width {
            item.left() - px(PREVIEW_GAP + PREVIEW_W)
        } else {
            right
        };
        anchored()
            .position(point(x, item.top()))
            .snap_to_window_with_margin(px(8.0))
            .child(card)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_height_fits_cover_and_text() {
        assert_eq!(card_height(160.0), 160.0 * 1.5 + 62.0);
        assert!(card_height(120.0) < card_height(CARD_W));
    }
}
