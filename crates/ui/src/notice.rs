//! Notices and toasts (UX.md 4.1 and 4.2).
//!
//! - [`notice`]: the one inline banner a page uses for a problem (or news) about what it
//!   shows. It sits under the page header; the page keeps drawing whatever it has (cached
//!   data) below it, so a failure never reads as "nothing here".
//! - [`toast_card`]: a short-lived message about something the user just did, with an
//!   optional action (Undo). The app stacks them in the bottom-right corner.

use crate::typography::ui_size;
use gpui::{
    Div, Hsla, ParentElement as _, SharedString, Styled as _, div, prelude::FluentBuilder as _, px,
};

use crate::icons::{Icon, icon};
use crate::theme::{Theme, layout};

/// How serious a notice is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// Neutral news ("Showing the schedule from 2 hours ago").
    Info,
    /// Something did not work but the page still has data, or it will retry.
    Warning,
    /// Something failed and there is nothing to show instead.
    Error,
}

impl Severity {
    fn tones(self, theme: &Theme) -> (Hsla, Hsla, Icon) {
        match self {
            Severity::Info => (theme.text_muted, theme.text, Icon::Info),
            Severity::Warning => (theme.warning, theme.text, Icon::Warning),
            Severity::Error => (theme.danger, theme.text, Icon::Warning),
        }
    }
}

/// An inline banner: icon, a one-line message, an optional muted detail line. The caller
/// appends its action buttons (Retry, Settings) as further children; they sit on the right.
pub fn notice(
    theme: &Theme,
    severity: Severity,
    message: impl Into<SharedString>,
    detail: Option<SharedString>,
) -> Div {
    let (tone, text, glyph) = severity.tones(theme);
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout::SPACE_MD))
        .px(px(layout::SPACE_MD))
        .py(px(10.0))
        .rounded(px(layout::CARD_RADIUS - 2.0))
        .border_1()
        .border_color(tone.opacity(0.28))
        .bg(tone.opacity(0.07))
        .child(icon(glyph).size(px(16.0)).flex_none().text_color(tone))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_BODY))
                        .text_color(text)
                        .child(message.into()),
                )
                .when_some(detail, |el, d| {
                    el.child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_muted)
                            .child(d),
                    )
                }),
        )
}

/// A toast: icon, message and (from the caller) an action and a close button. Frosted
/// like the other floating cards when the app mounts it.
pub fn toast_card(theme: &Theme, error: bool, message: impl Into<SharedString>) -> Div {
    let tone = if error {
        theme.danger
    } else {
        theme.text_muted
    };
    div()
        .w(px(360.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .pl(px(layout::SPACE_MD))
        .pr(px(layout::SPACE_XS + 2.0))
        .py(px(layout::SPACE_XS + 2.0))
        .min_h(px(44.0))
        .rounded(px(layout::CARD_RADIUS))
        .border_1()
        .border_color(if error {
            theme.danger.opacity(0.35)
        } else {
            theme.float_border()
        })
        .bg(theme.float_bg())
        .shadow(theme.float_shadow())
        .text_size(ui_size(layout::TEXT_BODY))
        .text_color(theme.text)
        .child(
            icon(if error { Icon::Warning } else { Icon::Check })
                .size(px(15.0))
                .flex_none()
                .text_color(tone),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(crate::score::score_text(theme, message)),
        )
}
