//! G5 (MOTION.md 5, Decisions 14): rubber-band selection in card grids. A drag that starts
//! on empty grid space draws a translucent rectangle; the cards it touches join the selection
//! live. Shift keeps what was selected before. A click without a drag changes nothing.

use gpui::{
    AnyElement, Bounds, Context, IntoElement as _, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Styled as _, div, point, px, size,
};
use seiton_core::AnimeId;
use seiton_ui::anime::card_height;
use seiton_ui::theme::Theme;

use super::page::CollectionPage;
use super::{CARD_GAP, Collection, PAGE_X};

/// Travel before a press on empty space becomes a marquee.
const START: f32 = 4.0;

/// A marquee under way.
#[derive(Clone, Debug)]
pub(crate) struct Marquee {
    c: Collection,
    from: Point<Pixels>,
    to: Point<Pixels>,
    /// The selection to keep (Shift), in order.
    base: Vec<AnimeId>,
    dragging: bool,
}

/// The rectangle spanned by two corners.
pub fn span(a: Point<Pixels>, b: Point<Pixels>) -> Bounds<Pixels> {
    let origin = point(a.x.min(b.x), a.y.min(b.y));
    let end = point(a.x.max(b.x), a.y.max(b.y));
    Bounds::from_corners(origin, end)
}

/// The ids whose card intersects `rect`, in `cards` order.
pub fn hits(rect: Bounds<Pixels>, cards: &[(AnimeId, Bounds<Pixels>)]) -> Vec<AnimeId> {
    cards
        .iter()
        .filter(|(_, b)| b.intersects(&rect))
        .map(|(id, _)| *id)
        .collect()
}

impl CollectionPage {
    /// Window bounds of every visible card of `c` (and whether `hit_point`, if any, falls on
    /// any visible card line). Calls `bounds_for_item` once per visible line instead of once
    /// per item across the whole collection.
    fn visible_cards(
        &self,
        c: Collection,
        hit_point: Option<Point<Pixels>>,
    ) -> (Vec<(AnimeId, Bounds<Pixels>)>, bool) {
        let v = self.views.get(c);
        let Some(state) = v.list.as_ref() else {
            return (Vec::new(), false);
        };
        let vp = state.viewport_bounds();
        let top_line = state.logical_scroll_top().item_ix;
        let card_w = v.card_w as f32;
        let card_h = card_height(card_w);
        let order = self.items.order(c);
        let mut out = Vec::new();
        let mut on_grid = false;

        // First card line at or above the visible top line (in case it partially overlaps).
        let start_slot = v
            .line_start
            .partition_point(|&first_item| {
                v.item_line.get(first_item).copied().unwrap_or(0) < top_line
            })
            .saturating_sub(1);

        for slot in start_slot..v.line_start.len() {
            let first = v.line_start[slot];
            let Some(&line) = v.item_line.get(first) else {
                break;
            };
            let Some(b) = state.bounds_for_item(line) else {
                continue;
            };
            if b.origin.y > vp.bottom() {
                break;
            }
            if b.bottom() < vp.top() {
                continue;
            }
            if let Some(p) = hit_point
                && b.contains(&p)
            {
                on_grid = true;
            }
            let end = v.line_start.get(slot + 1).copied().unwrap_or(order.len());
            for (col, &id) in order[first..end.min(order.len())].iter().enumerate() {
                let x = b.origin.x + px(PAGE_X + col as f32 * (card_w + CARD_GAP));
                out.push((
                    id,
                    Bounds::new(point(x, b.origin.y), size(px(card_w), px(card_h))),
                ));
            }
        }
        (out, on_grid)
    }

    /// A press in `c`'s card grid: arm a marquee when it is on empty space beside the cards.
    pub(super) fn marquee_down(
        &mut self,
        c: Collection,
        ev: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let (rects, on_grid) = self.visible_cards(c, Some(ev.position));
        if !on_grid || rects.iter().any(|(_, b)| b.contains(&ev.position)) {
            return;
        }
        let base = if ev.modifiers.shift {
            self.items.selected(c)
        } else {
            Vec::new()
        };
        self.marquee = Some(Marquee {
            c,
            from: ev.position,
            to: ev.position,
            base,
            dragging: false,
        });
        cx.notify();
    }

    pub(super) fn marquee_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(m) = self.marquee.as_mut() else {
            return;
        };
        if ev.pressed_button != Some(MouseButton::Left) {
            self.marquee = None;
            cx.notify();
            return;
        }
        m.to = ev.position;
        let travel = m.to - m.from;
        if !m.dragging && f32::from(travel.x).hypot(f32::from(travel.y)) < START {
            return;
        }
        m.dragging = true;
        let (c, rect, base) = (m.c, span(m.from, m.to), m.base.clone());
        let (rects, _) = self.visible_cards(c, None);
        let hit = hits(rect, &rects);
        let order = self.items.order_rc(c);
        self.items.selection_mut(c).set_marquee(&base, &hit, &order);
        cx.notify();
    }

    pub(super) fn marquee_up(&mut self, _ev: &MouseUpEvent, cx: &mut Context<Self>) {
        if self.marquee.take().is_some() {
            cx.notify();
        }
    }

    /// The rectangle, drawn over the grid of `c` (`origin`: the grid's window origin).
    pub(super) fn marquee_rect(
        &self,
        c: Collection,
        origin: Point<Pixels>,
        theme: &Theme,
    ) -> Option<AnyElement> {
        let m = self.marquee.as_ref().filter(|m| m.c == c && m.dragging)?;
        let r = span(m.from, m.to);
        Some(
            div()
                .absolute()
                .left(r.origin.x - origin.x)
                .top(r.origin.y - origin.y)
                .w(r.size.width)
                .h(r.size.height)
                .rounded(px(seiton_ui::theme::layout::RADIUS_SM))
                .border_1()
                .border_color(theme.accent.opacity(0.7))
                .bg(theme.accent.opacity(0.12))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn the_rectangle_takes_every_card_it_touches() {
        let cards = [
            (AnimeId(1), b(0.0, 0.0, 100.0, 150.0)),
            (AnimeId(2), b(120.0, 0.0, 100.0, 150.0)),
            (AnimeId(3), b(0.0, 180.0, 100.0, 150.0)),
        ];
        // Dragged up and left from below the second card into the first.
        let rect = span(point(px(150.0), px(160.0)), point(px(90.0), px(140.0)));
        assert_eq!(hits(rect, &cards), [AnimeId(1), AnimeId(2)]);
        assert!(
            hits(
                span(point(px(105.0), px(0.0)), point(px(115.0), px(170.0))),
                &cards
            )
            .is_empty()
        );
    }
}
