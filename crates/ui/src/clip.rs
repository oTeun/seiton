//! Rounded clipping. gpui's content mask is a rectangle: `.rounded(r).overflow_hidden()`
//! rounds the parent's own background, but its children are clipped square. So every
//! child that reaches a rounded corner must carry the radius itself. These helpers do
//! that, so a new layer cannot forget it.

use gpui::{Bounds, Corners, Div, Pixels, Styled, div, px};

/// The radius for a child inside a parent rounded to `outer` with a `border` wide border:
/// children sit inside the border, where the curve is tighter.
pub fn inner_radius(outer: f32, border: f32) -> f32 {
    (outer - border).max(0.0)
}

/// An absolute layer filling its parent, rounded to `radius` (the parent's inner radius,
/// see [`inner_radius`]). Use it for every backdrop, scrim, gradient or outline over
/// rounded art.
pub fn layer(radius: f32) -> Div {
    div().absolute().inset_0().rounded(px(radius))
}

/// Segment `i` of `n` in a row of segments that fills a pill (`rounded_full`) track:
/// the first rounds its left end, the last its right end.
pub fn pill_segment<E: Styled>(el: E, i: usize, n: usize) -> E {
    let el = if i == 0 { el.rounded_l_full() } else { el };
    if i + 1 == n { el.rounded_r_full() } else { el }
}

/// The corners for a picture painted at `at` (with `window.paint_image`) inside a box of
/// `card` bounds whose corners are `round`: a corner of the picture is rounded where it
/// lands on the box's corner, and square elsewhere.
pub fn corners_at(
    at: Bounds<Pixels>,
    card: Bounds<Pixels>,
    round: Corners<Pixels>,
) -> Corners<Pixels> {
    let on = |a: Pixels, b: Pixels| (f32::from(a) - f32::from(b)).abs() < 0.5;
    let (left, right) = (on(at.left(), card.left()), on(at.right(), card.right()));
    let (top, bottom) = (on(at.top(), card.top()), on(at.bottom(), card.bottom()));
    let pick = |hit: bool, r: Pixels| if hit { r } else { px(0.0) };
    Corners {
        top_left: pick(top && left, round.top_left),
        top_right: pick(top && right, round.top_right),
        bottom_right: pick(bottom && right, round.bottom_right),
        bottom_left: pick(bottom && left, round.bottom_left),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn inner_radius_shrinks_by_the_border_and_stops_at_zero() {
        assert_eq!(inner_radius(12.0, 1.0), 11.0);
        assert_eq!(inner_radius(1.0, 2.0), 0.0);
    }

    #[test]
    fn a_picture_filling_the_box_takes_all_its_corners() {
        let card = rect(10.0, 10.0, 200.0, 100.0);
        let c = corners_at(card, card, Corners::all(px(8.0)));
        assert_eq!(c, Corners::all(px(8.0)));
    }

    #[test]
    fn a_picture_on_the_top_edge_rounds_only_its_top_corners() {
        let card = rect(0.0, 0.0, 200.0, 100.0);
        let c = corners_at(rect(0.0, 0.0, 200.0, 60.0), card, Corners::all(px(8.0)));
        assert_eq!(c.top_left, px(8.0));
        assert_eq!(c.top_right, px(8.0));
        assert_eq!(c.bottom_left, px(0.0));
        assert_eq!(c.bottom_right, px(0.0));
    }

    #[test]
    fn only_the_corners_the_box_rounds_are_rounded() {
        let card = rect(0.0, 0.0, 100.0, 50.0);
        let round = Corners {
            top_right: px(6.0),
            ..Default::default()
        };
        let c = corners_at(card, card, round);
        assert_eq!(c, round);
    }
}
