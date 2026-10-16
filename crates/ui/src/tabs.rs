//! Segmented tabs (settings sections, list view switcher).

use crate::typography::ui_size;
use gpui::{
    Div, InteractiveElement as _, ParentElement as _, SharedString, Styled as _, div,
    prelude::FluentBuilder as _, px,
};

use crate::theme::{Theme, layout, wash};

/// The tab strip container: an outlined track, so the unselected tabs read as
/// buttons too (#116).
pub fn tab_bar(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(layout::CONTROL_RADIUS + 4.0))
        .border_1()
        .border_color(theme.border_strong)
}

/// One tab: active tabs carry the selected wash and bright text. The caller adds
/// `.id(..)` and click, which makes it a keyboard control ([`crate::focus::control`]).
pub fn tab(theme: &Theme, label: impl Into<SharedString>, active: bool) -> Div {
    let text = theme.text;
    crate::focus::control(div(), theme)
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(layout::CONTROL_RADIUS + 2.0))
        .text_size(ui_size(layout::TEXT_BODY))
        .cursor_pointer()
        .text_color(if active { text } else { theme.text_muted })
        .when(active, |el| {
            el.bg(theme.selected_bg())
                .font_weight(gpui::FontWeight::MEDIUM)
        })
        .when(!active, |el| {
            el.hover(move |s| s.bg(wash(0.06)).text_color(text))
        })
        .child(label.into())
}
