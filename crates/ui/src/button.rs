//! Buttons. Recipes return a plain [`Div`]; the caller adds `.id(..)` and
//! `.on_click(..)`. With the id they are keyboard controls ([`crate::focus::control`]):
//! Tab reaches them and Enter or Space clicks them.

use crate::typography::ui_size;
use gpui::{
    Div, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Styled as _,
    div, prelude::FluentBuilder as _, px,
};

use crate::clip::{even_fill, inner_radius, rounded_segment, segment_corners};
use crate::hover::{wash_layer, wash_layer_corners};
use crate::icons::{Icon, icon};
use crate::theme::{Theme, layout, wash, wash_level};

/// A button's frame with its hover and press wash (MOTION.md 4.1): `hover` and `press` are
/// the wash colours; the layer is the first child so the label paints over it.
fn base_button(theme: &Theme, hover: Hsla, press: Hsla) -> Div {
    crate::focus::control(div(), theme)
        .relative()
        .child(wash_layer("wash", hover, press, layout::CONTROL_RADIUS))
        // Buttons keep their label on one line; rows shrink their text, not the button.
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        // One height for every control (#348), so a button lines up with the select, field
        // or segmented control beside it whatever its label.
        .h(ui_size(layout::CONTROL_H))
        .px(px(12.0))
        .rounded(px(layout::CONTROL_RADIUS))
        .text_size(ui_size(layout::TEXT_BODY))
        .cursor_pointer()
}

/// Quiet text button: muted to bright text, hover wash. It has no fill, so a resting
/// outline marks it as a button (#116).
pub fn btn_ghost(theme: &Theme, label: impl Into<SharedString>) -> Div {
    let (muted, text) = (theme.text_muted, theme.text);
    base_button(theme, wash(wash_level::HOVER), wash(wash_level::PRESSED))
        .border_1()
        .border_color(theme.border_strong)
        .text_color(muted)
        .hover(move |s| s.text_color(text))
        .child(label.into())
}

/// [`btn_ghost`] for a destructive action (Remove, Delete…, Clear all…): danger text that
/// stays danger on hover. gpui allows one hover style per element, so a caller's
/// `.text_color(danger)` on a plain ghost button turned white on hover (#348).
pub fn btn_ghost_danger(theme: &Theme, label: impl Into<SharedString>) -> Div {
    let danger = theme.danger;
    base_button(theme, wash(wash_level::HOVER), wash(wash_level::PRESSED))
        .border_1()
        .border_color(theme.border_strong)
        .text_color(danger.opacity(0.9))
        .hover(move |s| s.text_color(danger))
        .child(label.into())
}

/// Primary call to action: light plate, near-black text.
pub fn btn_primary(theme: &Theme, label: impl Into<SharedString>) -> Div {
    btn_primary_enabled(theme, label, true)
}

/// [`btn_primary`] that can be disabled: `enabled = false` dims it to 45% with no hover
/// and the default cursor. gpui allows one hover style per element, so a caller cannot
/// override the recipe's hover afterwards.
pub fn btn_primary_enabled(theme: &Theme, label: impl Into<SharedString>, enabled: bool) -> Div {
    let (hover, press) = if enabled {
        (theme.on_solid.opacity(0.10), theme.on_solid.opacity(0.18))
    } else {
        (gpui::transparent_black(), gpui::transparent_black())
    };
    base_button(theme, hover, press)
        .bg(theme.solid)
        // Same 1 px frame as the outlined buttons, so a primary and a ghost button side by
        // side have the same height.
        .border_1()
        .border_color(theme.solid)
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.on_solid)
        .when(!enabled, |el| el.opacity(0.45).cursor_default())
        .child(label.into())
}

/// Destructive action: muted red plate.
pub fn btn_danger(theme: &Theme, label: impl Into<SharedString>) -> Div {
    base_button(
        theme,
        gpui::white().opacity(0.10),
        gpui::white().opacity(0.18),
    )
    .bg(theme.danger_strong)
    .border_1()
    .border_color(theme.danger_strong)
    .font_weight(gpui::FontWeight::MEDIUM)
    .text_color(gpui::white())
    .child(label.into())
}

/// Square icon button (24 px by default) with a hover wash; `enabled = false`
/// dims it to 35% and ignores the pointer, like Zeron's history buttons.
pub fn icon_button(theme: &Theme, glyph: Icon, enabled: bool) -> Div {
    // Occlude so clicks never fall through to the titlebar drag strip.
    icon_button_inline(theme, glyph, enabled).occlude()
}

/// Like [`icon_button`], without `.occlude()`: for icon buttons inside a hovered card or
/// row, so hovering the button keeps the parent hovered instead of hiding controls shown on
/// hover. Callers stop click propagation when the parent also handles clicks.
pub fn icon_button_inline(theme: &Theme, glyph: Icon, enabled: bool) -> Div {
    icon_plate(theme, icon(glyph), enabled).size(px(24.0))
}

/// [`icon_button`] of `size` px with an icon of `glyph_size`, such as the player controls.
pub fn icon_button_sized(
    theme: &Theme,
    glyph: Icon,
    enabled: bool,
    size: f32,
    glyph_size: f32,
) -> Div {
    icon_plate(theme, icon(glyph).size(px(glyph_size)), enabled)
        .size(px(size))
        .occlude()
}

fn icon_plate(theme: &Theme, glyph: impl IntoElement, enabled: bool) -> Div {
    let (muted, text) = (theme.text_muted, theme.text);
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(layout::CONTROL_RADIUS))
        // The glyph takes the text colour from here, so the hover below brightens it (#348).
        .text_color(muted)
        .child(glyph)
        .when(enabled, |el| {
            crate::focus::control(el, theme)
                .cursor_pointer()
                .hover(move |s| s.bg(wash(0.11)).text_color(text))
        })
        .when(!enabled, |el| el.opacity(0.35))
}

/// [`icon_button`] whose wash fades in and out (Zeron's hover fade) instead of
/// switching instantly. `hover` is the eased amount from
/// [`crate::hover::hover_amount`]; the caller keys the element and attaches
/// [`crate::hover::hover_listener`] with the same key.
pub fn icon_button_faded(theme: &Theme, glyph: Icon, enabled: bool, hover: f32) -> Div {
    use crate::hover::{blend, fade_wash};
    let t = if enabled { hover } else { 0.0 };
    div()
        .size(px(24.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(layout::CONTROL_RADIUS))
        .occlude()
        .bg(fade_wash(wash(0.11), t))
        .child(icon(glyph).text_color(blend(theme.text_muted, theme.text, t)))
        .when(enabled, |el| el.cursor_pointer())
        .when(!enabled, |el| el.opacity(0.35))
}

/// Visual tone of a [`split_button`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitTone {
    /// Filled primary plate (`Download`).
    Primary,
    /// Amber outline + subtle tint (`Start`, `Pick`).
    Amber,
    /// Danger outline + subtle tint (`Retry`, `Resume` after failure).
    Danger,
    /// Neutral outline (`Pause`, `Resume`, quiet `Download`).
    Quiet,
    /// Main half disabled (35% opacity, not clickable), chevron half active.
    DisabledMain,
}

/// The three pieces of a split download button: an outer rounded frame and its two halves.
/// Neither half calls `.occlude()`, so hovering either half keeps the card underneath hovered.
pub struct SplitButtonParts {
    pub frame: Div,
    pub main: Div,
    /// `None` without `releases`: there is no releases card to open.
    pub chevron: Option<Div>,
}

/// Split download button (height [`layout::CONTROL_H`]): main action half on the left, releases
/// chevron half on the right, the latter only with `releases`. Callers attach `.id(..)`,
/// `.on_click(..)` and `.tooltip(..)` to `main` and `chevron`, then mount them inside `frame`.
pub fn split_button(
    theme: &Theme,
    tone: SplitTone,
    glyph: Icon,
    label: Option<SharedString>,
    compact: bool,
    releases: bool,
) -> SplitButtonParts {
    let halves = if releases { 2 } else { 1 };
    let inner = inner_radius(layout::CONTROL_RADIUS, 1.0);
    let (
        frame_bg,
        frame_border,
        divider,
        main_fg,
        main_hover_fg,
        chev_fg,
        chev_hover_fg,
        h_wash,
        p_wash,
    ) = match tone {
        SplitTone::Primary => (
            gpui::transparent_black(),
            gpui::transparent_black(),
            theme.on_solid.opacity(0.18),
            theme.on_solid,
            theme.on_solid,
            theme.on_solid,
            theme.on_solid,
            theme.on_solid.opacity(0.12),
            theme.on_solid.opacity(0.18),
        ),
        SplitTone::Amber => (
            theme.warning.opacity(0.08),
            theme.warning.opacity(0.48),
            theme.warning.opacity(0.28),
            theme.warning,
            theme.warning,
            theme.warning,
            theme.warning,
            theme.warning.opacity(0.14),
            theme.warning.opacity(0.22),
        ),
        SplitTone::Danger => (
            theme.danger.opacity(0.08),
            theme.danger.opacity(0.48),
            theme.danger.opacity(0.28),
            theme.danger,
            theme.danger,
            theme.danger,
            theme.danger,
            theme.danger.opacity(0.14),
            theme.danger.opacity(0.22),
        ),
        SplitTone::Quiet => (
            gpui::transparent_black(),
            theme.border,
            theme.border,
            theme.text_muted,
            theme.text,
            theme.text_faint,
            theme.text,
            wash(wash_level::HOVER),
            wash(wash_level::PRESSED),
        ),
        SplitTone::DisabledMain => (
            wash(wash_level::SUBTLE),
            theme.border,
            theme.border,
            theme.text_faint,
            theme.text_faint,
            theme.text_muted,
            theme.text,
            wash(wash_level::HOVER),
            wash(wash_level::PRESSED),
        ),
    };

    let mut frame = div()
        .relative()
        .flex_none()
        .flex()
        .flex_row()
        .items_stretch()
        .h(ui_size(layout::CONTROL_H))
        .rounded(px(layout::CONTROL_RADIUS))
        .border_1()
        .border_color(frame_border)
        .bg(frame_bg);
    // The one bright fill: it has to fade as one piece, border included.
    if tone == SplitTone::Primary {
        frame = frame.child(even_fill(layout::CONTROL_RADIUS, 1.0, theme.solid));
    }

    let main_enabled = tone != SplitTone::DisabledMain;
    let main_px = if compact { 8.0 } else { 10.0 };
    let main_gap = if compact {
        layout::SPACE_XS
    } else {
        layout::SPACE_XS_SM
    };
    let icon_only_w = if compact { 30.0 } else { 32.0 };
    let chev_w = if compact { 24.0 } else { 26.0 };

    let main_glyph = if glyph == Icon::Spinner && !main_enabled {
        crate::loader::spinner("sb-spin", 14.0, main_fg).into_any_element()
    } else {
        gpui::IntoElement::into_any_element(icon(glyph).size(px(14.0)))
    };

    let mut main = rounded_segment(div(), 0, halves, inner)
        .relative()
        .h_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .text_size(ui_size(layout::TEXT_SMALL))
        .font_weight(gpui::FontWeight::MEDIUM)
        .whitespace_nowrap()
        .text_color(main_fg);

    if label.is_some() {
        main = main.px(px(main_px)).gap(px(main_gap));
    } else {
        main = main.w(px(icon_only_w));
    }

    if main_enabled {
        main = crate::focus::control(main, theme)
            .cursor_pointer()
            .child(wash_layer_corners(
                "wash",
                h_wash,
                p_wash,
                segment_corners(0, halves, inner),
            ))
            .hover(move |s| s.text_color(main_hover_fg));
    } else {
        main = main.opacity(0.35).cursor_default();
    }

    main = main.child(main_glyph).children(label);

    let chevron = releases.then(|| {
        crate::focus::control(rounded_segment(div(), 1, 2, inner), theme)
            .relative()
            .w(px(chev_w))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .border_l_1()
            .border_color(divider)
            .text_color(chev_fg)
            .cursor_pointer()
            .child(wash_layer_corners(
                "wash",
                h_wash,
                p_wash,
                segment_corners(1, 2, inner),
            ))
            .hover(move |s| s.text_color(chev_hover_fg))
            .child(icon(Icon::ChevronDown).size(px(13.0)))
    });

    SplitButtonParts {
        frame,
        main,
        chevron,
    }
}
