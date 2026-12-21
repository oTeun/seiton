//! Badges and inline notice chips (UI-10).

use crate::typography::ui_size;
use gpui::{Div, ParentElement as _, SharedString, Styled as _, div, px};

use crate::icons::{Icon, icon};
use crate::theme::{Theme, layout};

/// Neutral pill (counts, tags).
pub fn badge(theme: &Theme, label: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(7.0))
        .py(px(1.0))
        .rounded_full()
        .bg(theme.wash(0.08))
        .text_size(ui_size(layout::TEXT_TINY))
        .text_color(theme.text_muted)
        .child(label.into())
}

/// Accent pill (queue count, "new").
pub fn badge_accent(theme: &Theme, label: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(7.0))
        .py(px(1.0))
        .rounded_full()
        .bg(theme.accent_strong.opacity(0.30))
        .text_size(ui_size(layout::TEXT_TINY))
        .text_color(theme.accent)
        .child(label.into())
}

/// Emerald status pill.
pub fn badge_success(theme: &Theme, label: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(7.0))
        .py(px(1.0))
        .rounded_full()
        .bg(theme.success.opacity(0.12))
        .text_size(ui_size(layout::TEXT_TINY))
        .text_color(theme.success_muted.opacity(0.9))
        .child(label.into())
}

/// Inline tinted error/warning chip: border accent at .16, fill accent at .05.
pub fn notice_chip(theme: &Theme, warning: bool, message: impl Into<SharedString>) -> Div {
    let (accent, muted) = if warning {
        (theme.warning, theme.warning_muted)
    } else {
        (theme.danger, theme.danger_muted)
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .rounded(px(layout::CARD_RADIUS))
        .border_1()
        .border_color(accent.opacity(0.16))
        .bg(accent.opacity(0.05))
        .px(px(12.0))
        .py(px(8.0))
        .text_size(ui_size(layout::TEXT_SMALL))
        .line_height(ui_size(16.0))
        .text_color(muted.opacity(0.9))
        .child(
            icon(Icon::Warning)
                .flex_none()
                .size(px(14.0))
                .text_color(accent),
        )
        .child(div().flex_1().min_w_0().child(message.into()))
}
