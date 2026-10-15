//! Spinner and skeleton placeholders (UI-09).

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, ElementId, Hsla, IntoElement, Styled as _, Transformation, div,
    percentage, px,
};

use crate::icons::{Icon, icon};
use crate::theme::ink;

/// A rotating arc, `size` px, tinted `color`. One turn per 900 ms.
pub fn spinner(id: impl Into<ElementId>, size: f32, color: Hsla) -> impl IntoElement {
    icon(Icon::Spinner)
        .size(px(size))
        .text_color(color)
        .with_animation(
            id,
            Animation::new(Duration::from_millis(900)).repeat(),
            |svg, t| svg.with_transformation(Transformation::rotate(percentage(t))),
        )
}

/// A pulsing placeholder bar of `width` x `height` px (rounded to half height).
pub fn skeleton_bar(id: impl Into<ElementId>, width: f32, height: f32) -> impl IntoElement {
    div()
        .w(px(width))
        .h(px(height))
        .rounded(px(height / 2.0))
        .bg(ink(0.08))
        .with_animation(
            id,
            Animation::new(Duration::from_millis(1600))
                .repeat()
                .with_easing(gpui::pulsating_between(0.35, 0.85)),
            |el, t| el.opacity(t),
        )
}
