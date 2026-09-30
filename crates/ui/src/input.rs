//! Text input: gpui-base's single-line editing engine inside Zeron's field frame.

use gpui::{Div, Entity, ParentElement as _, Styled as _, div, px};
use gpui_base::input::{Input, InputState};

use crate::icons::{Icon, icon};
use crate::theme::{Theme, hairline, ink, layout};

/// Zeron's dialog/text field frame around an [`InputState`] entity: radius 8,
/// hairline .08, ink .04, 14 px text.
pub fn text_input(theme: &Theme, state: &Entity<InputState>) -> Div {
    div()
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(hairline(0.08))
        .bg(ink(0.04))
        .text_size(px(layout::TEXT_FIELD))
        .text_color(theme.text)
        .child(Input::new(state))
}

/// A compact search field: magnifier glyph plus [`Input`], 28 px tall.
pub fn search_field(theme: &Theme, state: &Entity<InputState>) -> Div {
    div()
        .h(px(28.0))
        .px(px(8.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(hairline(0.08))
        .bg(ink(0.04))
        .text_size(px(layout::TEXT_BODY))
        .text_color(theme.text)
        .child(
            icon(Icon::Search)
                .size(px(14.0))
                .text_color(theme.text_faint),
        )
        .child(div().flex_1().child(Input::new(state)))
}
