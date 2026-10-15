//! Thin auto-fading scrollbars (gpui-base) and scroll containers (UI-08).

use gpui::{
    Div, InteractiveElement as _, ParentElement as _, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_base::Scrollbar;

use crate::frost::edge_faded;

/// A vertically scrolling column: content in `body`, an overlay thin scrollbar,
/// and the top/bottom edge fade wherever content overflows. `id` must be unique.
pub fn scroll_column(id: &'static str, handle: &ScrollHandle, body: Div) -> Div {
    div()
        .relative()
        .size_full()
        .child(edge_faded(
            handle,
            div()
                .id(id)
                .size_full()
                .overflow_y_scroll()
                .track_scroll(handle)
                .child(body),
        ))
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right(px(2.0))
                .child(Scrollbar::vertical(handle)),
        )
}
