//! Tabs (UX.md 4.1): two styles only.
//!
//! - **Underline tabs** ([`underline_bar`] + [`underline_tab`]) switch between sections of a
//!   page: list statuses, Library views, Torrents, Seasons.
//! - **Segmented controls** ([`tab_bar`] + [`segment`]) pick a mode in place: My list / All
//!   airing, view options, settings choices.
//!
//! Both slide one indicator between tabs (MOTION.md 4.5): every tab records its bounds while
//! it prepaints, and the bar's indicator, which paints after every prepaint of the frame,
//! eases towards the active one. A bar's tabs share its `bar` key.

use std::collections::HashMap;

use crate::typography::ui_size;
use gpui::{
    App, Bounds, Div, Global, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    SharedString, Styled as _, Window, canvas, div, fill, point, prelude::FluentBuilder as _, px,
    size,
};

use crate::motion::{Animated, MOVE};
use crate::theme::{Theme, layout};

/// Where every bar's tabs were drawn last frame and where its indicator is.
#[derive(Default)]
struct Indicators {
    bars: HashMap<SharedString, Bar>,
}

impl Global for Indicators {}

#[derive(Default)]
struct Bar {
    rects: HashMap<usize, Bounds<Pixels>>,
    active: Option<usize>,
    left: Option<Animated>,
    width: Option<Animated>,
}

/// Which indicator a bar paints.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    Underline,
    Segment,
}

/// Record tab `ix` of `bar` (an absolutely positioned, zero-cost child of the tab).
fn marker(bar: SharedString, ix: usize, active: bool) -> impl IntoElement {
    canvas(
        move |bounds, _window, cx: &mut App| {
            let state = cx
                .default_global::<Indicators>()
                .bars
                .entry(bar)
                .or_default();
            state.rects.insert(ix, bounds);
            if active {
                state.active = Some(ix);
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// The segment track's outer radius.
const TRACK_RADIUS: f32 = layout::CONTROL_RADIUS + 2.0;

/// A segment's radius: concentric with the track inside its 1 px outline and padding.
fn segment_radius() -> f32 {
    crate::clip::inner_radius(
        crate::clip::inner_radius(TRACK_RADIUS, 1.0),
        layout::SPACE_2XS,
    )
}

/// The sliding indicator of `bar`, drawn first inside the bar.
fn indicator(theme: &Theme, bar: SharedString, style: Style) -> impl IntoElement {
    let (underline, plate, edge) = (theme.text, theme.surface_card, theme.border);
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| {
            let reduced = cx.reduce_motion();
            let Some(state) = cx.default_global::<Indicators>().bars.get_mut(&bar) else {
                return;
            };
            let Some(rect) = state.active.and_then(|ix| state.rects.get(&ix)).copied() else {
                return;
            };
            let x = f32::from(rect.origin.x - bounds.origin.x);
            let w = f32::from(rect.size.width);
            let left = state.left.get_or_insert_with(|| Animated::new(x, MOVE));
            left.set_target(x, reduced);
            let (x, moving_x) = left.value(reduced);
            let width = state.width.get_or_insert_with(|| Animated::new(w, MOVE));
            width.set_target(w, reduced);
            let (w, moving_w) = width.value(reduced);
            // Only this frame's tabs count; a tab that went away must not hold a slot.
            state.rects.clear();
            state.active = None;
            if moving_x || moving_w {
                window.request_animation_frame();
            }
            let origin_x = bounds.origin.x + px(x);
            match style {
                Style::Underline => window.paint_quad(
                    fill(
                        Bounds::new(
                            point(origin_x, rect.origin.y + rect.size.height - px(2.0)),
                            size(px(w), px(2.0)),
                        ),
                        underline,
                    )
                    .corner_radii(px(1.0)),
                ),
                Style::Segment => window.paint_quad(
                    fill(
                        Bounds::new(
                            point(origin_x, rect.origin.y),
                            size(px(w), rect.size.height),
                        ),
                        plate,
                    )
                    .corner_radii(px(segment_radius()))
                    .border_widths(px(1.0))
                    .border_color(edge),
                ),
            }
        },
    )
    .absolute()
    .inset_0()
}

/// The row of underline tabs for page sections; `bar` keys its indicator.
pub fn underline_bar(theme: &Theme, bar: impl Into<SharedString>) -> Div {
    div()
        .relative()
        .flex()
        .flex_row()
        .flex_none()
        .items_end()
        .gap(px(layout::SPACE_XL - 4.0))
        .border_b_1()
        .border_color(theme.border)
        .child(indicator(theme, bar.into(), Style::Underline))
}

/// One underline tab with an optional count. The caller adds `.id(..)` and click, which
/// makes it a keyboard control.
pub fn underline_tab(
    theme: &Theme,
    bar: impl Into<SharedString>,
    ix: usize,
    label: impl Into<SharedString>,
    count: Option<usize>,
    active: bool,
) -> Div {
    let (text, muted, faint) = (theme.text, theme.text_muted, theme.text_faint);
    crate::focus::control(div(), theme)
        .relative()
        .flex()
        .flex_row()
        .items_baseline()
        .gap(px(6.0))
        .pt(px(layout::SPACE_XS))
        .pb(px(10.0))
        .text_size(ui_size(layout::TEXT_BODY))
        .cursor_pointer()
        .text_color(if active { text } else { muted })
        .when(active, |el| el.font_weight(gpui::FontWeight::MEDIUM))
        .when(!active, |el| el.hover(move |s| s.text_color(text)))
        .child(marker(bar.into(), ix, active))
        .child(label.into())
        .when_some(count, |el, n| {
            el.child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(if active { muted } else { faint })
                    .child(SharedString::from(n.to_string())),
            )
        })
}

/// The segmented-control track: an outlined plate the selected segment slides inside.
/// `bar` keys its indicator.
pub fn segment_track(theme: &Theme, bar: impl Into<SharedString>) -> Div {
    div()
        .relative()
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .gap(px(layout::SPACE_2XS))
        // The shared control height (#348); segments fill the track inside its padding.
        .h(ui_size(layout::CONTROL_H))
        .p(px(layout::SPACE_2XS))
        .rounded(px(TRACK_RADIUS))
        .bg(crate::theme::ink(0.04))
        .border_1()
        .border_color(theme.border_strong)
        .child(indicator(theme, bar.into(), Style::Segment))
}

/// One segment. The caller adds `.id(..)` and click.
pub fn segment(
    theme: &Theme,
    bar: impl Into<SharedString>,
    ix: usize,
    label: impl Into<SharedString>,
    active: bool,
) -> Div {
    let text = theme.text;
    crate::focus::control(div(), theme)
        .relative()
        // Fills the track, which has the height of the pills, fields and buttons beside it.
        .h_full()
        .flex()
        .items_center()
        .px(px(10.0))
        .rounded(px(segment_radius()))
        .text_size(ui_size(layout::TEXT_SMALL))
        .cursor_pointer()
        .text_color(if active { text } else { theme.text_muted })
        .when(active, |el| el.font_weight(gpui::FontWeight::MEDIUM))
        .when(!active, |el| el.hover(move |s| s.text_color(text)))
        .child(marker(bar.into(), ix, active))
        .child(label.into())
}

/// An icon-only segment (view switches); the caller adds `.id(..)`, a tooltip and click.
pub fn segment_icon(
    theme: &Theme,
    bar: impl Into<SharedString>,
    ix: usize,
    glyph: crate::icons::Icon,
    active: bool,
) -> Div {
    let text = theme.text;
    crate::focus::control(div(), theme)
        .relative()
        .w(px(28.0))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(segment_radius()))
        .cursor_pointer()
        .text_color(if active { text } else { theme.text_faint })
        .when(!active, |el| el.hover(move |s| s.text_color(text)))
        .child(marker(bar.into(), ix, active))
        .child(crate::icons::icon(glyph).size(px(14.0)))
}

/// Older name of [`segment_track`] for a bar whose tabs use [`tab`].
pub fn tab_bar(theme: &Theme) -> Div {
    segment_track(theme, "tab-bar-unkeyed")
}

/// A segment of a [`tab_bar`] without a sliding indicator (the selected plate is its own).
pub fn tab(theme: &Theme, label: impl Into<SharedString>, active: bool) -> Div {
    let text = theme.text;
    crate::focus::control(div(), theme)
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(segment_radius()))
        .text_size(ui_size(layout::TEXT_BODY))
        .cursor_pointer()
        .text_color(if active { text } else { theme.text_muted })
        // Every tab keeps a 1 px frame, so selecting one does not resize it and shift its
        // neighbours (#348).
        .border_1()
        .border_color(if active {
            theme.border
        } else {
            gpui::transparent_black()
        })
        .when(active, |el| {
            el.bg(theme.surface_card)
                .font_weight(gpui::FontWeight::MEDIUM)
        })
        .when(!active, |el| el.hover(move |s| s.text_color(text)))
        .child(label.into())
}
