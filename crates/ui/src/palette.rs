//! Command-palette recipes (UI-20): the card, recessed header/footer bands, key caps
//! and accelerator hints. Free functions over [`Theme`], like the rest of the crate.

use gpui::{
    Div, ParentElement as _, SharedString, Styled as _, div, prelude::FluentBuilder as _, px,
};

use crate::theme::{Theme, hairline, layout};
use crate::typography::ui_size;

/// The palette's floating card: hairline .10 outline, radius 14, clipped. Opaque
/// surfaces get a drop shadow (it would show through frost).
pub fn palette_card(theme: &Theme, width: f32) -> Div {
    div()
        .w(px(width))
        .rounded(px(layout::PALETTE_RADIUS))
        .border_1()
        .border_color(hairline(0.10))
        .bg(theme.float_bg())
        .when(!theme.is_frost(), |el| el.shadow_lg())
        .overflow_hidden()
        .flex()
        .flex_col()
        .text_color(theme.text)
        .text_size(ui_size(layout::TEXT_BODY))
}

/// A recessed strip (search header or key legend footer).
pub fn palette_band(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(12.0))
        .bg(theme.band)
}

/// One key cap (22 px, radius 5, ink .05) holding a key label.
pub fn key_cap(theme: &Theme, label: impl Into<SharedString>) -> Div {
    div()
        .h(px(20.0))
        .min_w(px(20.0))
        .px(px(5.0))
        .rounded(px(layout::RADIUS_SM))
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .bg(theme.ink(0.05))
        .border_1()
        .border_color(theme.hairline(0.06))
        .text_size(ui_size(layout::TEXT_TINY))
        .text_color(theme.text_muted)
        .child(label.into())
}

/// A shortcut shown as caps ("Ctrl", "K") separated by small gaps. `parts` come
/// from the app's keystroke formatter.
pub fn key_combo(theme: &Theme, parts: &[String]) -> Div {
    div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .children(parts.iter().map(|p| key_cap(theme, p.clone())))
}

/// A footer legend: key cap plus a tiny verb.
pub fn key_hint(theme: &Theme, cap: &'static str, label: &'static str) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(key_cap(theme, cap))
        .child(
            div()
                .text_size(ui_size(layout::TEXT_TINY))
                .text_color(theme.text_muted)
                .child(label),
        )
}
