//! Poster image element (UI-13): 2:3 cover crop with rounded mask, a spinner while
//! loading and a quiet placeholder when there is no image or it fails.

use gpui::{
    Div, ElementId, ImageSource, IntoElement as _, ObjectFit, ParentElement as _, Styled as _,
    StyledImage as _, div, img, px,
};

use crate::icons::{Icon, icon};
use crate::loader::spinner;
use crate::theme::{Theme, ink};

/// Poster aspect ratio (width / height).
pub const ASPECT: f32 = 2.0 / 3.0;

/// A `width`-px wide poster (height = 1.5 x width). `source` is a cached file
/// path or URL; `None` renders the placeholder. `id` scopes the spinner.
pub fn poster(
    theme: &Theme,
    id: impl Into<ElementId>,
    source: Option<ImageSource>,
    width: f32,
) -> Div {
    let radius = px((width * 0.06).clamp(4.0, 10.0));
    let (faint, wash) = (theme.text_faint, ink(0.05));
    let id: ElementId = id.into();
    let frame = div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(width / ASPECT))
        .rounded(radius)
        .overflow_hidden()
        .bg(wash)
        .border_1()
        .border_color(theme.border);
    let placeholder = move || {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                icon(Icon::Play)
                    .size(px(width * 0.22))
                    .text_color(faint.opacity(0.5)),
            )
            .into_any_element()
    };
    // The same id in both states, so a poster that arrives while shown fades in.
    let arrival = (id.clone(), "arrival");
    match source {
        Some(source) => frame.child(crate::eased::fade_on_arrival(
            arrival,
            true,
            img(source)
                .size_full()
                .object_fit(ObjectFit::Cover)
                .rounded(radius)
                .with_loading(move || {
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(spinner((id.clone(), "loading"), 16.0, faint))
                        .into_any_element()
                })
                .with_fallback(placeholder),
        )),
        None => frame.child(crate::eased::fade_on_arrival(arrival, false, placeholder())),
    }
}
