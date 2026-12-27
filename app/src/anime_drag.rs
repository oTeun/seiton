//! Dragging an anime card or row onto a list status (NAV-13). The sidebar's statuses light up
//! while something is dragged; when the sidebar does not show them (an icon rail, or
//! collapsed) a small card with the statuses takes their place.

use gpui::{
    AnyElement, App, Context, ImageSource, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Pixels, Point, Render, SharedString, Stateful, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use seiton_core::{Anime, AnimeId, ListGroup};
use seiton_ui::badge::badge;
use seiton_ui::frost::frosted;
use seiton_ui::menu::popover_card;
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, layout};

use crate::shell::Shell;
use crate::sidebar::nav_row;
use crate::state::AppState;

/// How far the pointer travels before a press counts as a drag. gpui starts one after 2 to
/// 4 px, which a plain click can cross.
const SLOP: f32 = 6.0;
const SHELF_W: f32 = 190.0;
const GHOST_W: f32 = 44.0;

/// The drag value of an anime card or row: the item it started on.
pub struct AnimeDrag(pub AnimeId);

/// What is being dragged: the item, or the whole selection it is part of.
pub struct Dragged {
    pub animes: Vec<Anime>,
    /// Where the pointer was when the drag began.
    pub from: Point<Pixels>,
}

impl Dragged {
    pub fn moved(&self, to: Point<Pixels>) -> bool {
        moved(self.from, to)
    }
}

fn moved(from: Point<Pixels>, to: Point<Pixels>) -> bool {
    f32::from(to.x - from.x).hypot(f32::from(to.y - from.y)) > SLOP
}

/// Whether the shelf goes on the left, next to a sidebar `sidebar_w` wide. Not when the drag
/// began there: the shelf would open under the pointer and take a drop nobody meant.
fn shelf_on_left(from_x: f32, sidebar_w: f32) -> bool {
    from_x > sidebar_w + 2.0 * layout::SPACE_LG + SHELF_W
}

impl AppState {
    /// An anime is on its way to a status.
    pub fn dragging(&self, window: &Window, cx: &App) -> bool {
        cx.has_active_drag()
            && self
                .dragged
                .as_ref()
                .is_some_and(|d| d.moved(window.mouse_position()))
    }

    /// Whether dropping on `group` would change anything.
    fn takes_drag(&self, group: ListGroup) -> bool {
        self.dragged
            .as_ref()
            .is_some_and(|d| d.animes.iter().any(|a| self.group_of(a.id) != Some(group)))
    }
}

/// What follows the pointer: the cover, with a count when a selection is dragged.
#[derive(Default)]
pub struct AnimeGhost {
    cover: Option<ImageSource>,
    count: usize,
    /// Where on the item it was grabbed: gpui draws the ghost from the item's corner.
    grabbed: Point<Pixels>,
    from: Point<Pixels>,
}

impl AnimeGhost {
    pub fn new(
        cover: Option<ImageSource>,
        count: usize,
        grabbed: Point<Pixels>,
        from: Point<Pixels>,
    ) -> Self {
        Self {
            cover,
            count,
            grabbed,
            from,
        }
    }
}

impl Render for AnimeGhost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let theme = Theme::of(cx).clone();
        let shown = self.count > 0 && moved(self.from, window.mouse_position());
        div()
            .pl(self.grabbed.x + px(layout::SPACE_MD))
            .pt(self.grabbed.y + px(layout::SPACE_MD))
            .when(shown, |el| {
                el.child(
                    div()
                        .relative()
                        .w(px(GHOST_W))
                        .opacity(0.9)
                        .child(
                            poster(&theme, "drag-ghost", self.cover.clone(), GHOST_W).shadow_lg(),
                        )
                        .when(self.count > 1, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .top(px(-layout::SPACE_SM))
                                    .right(px(-layout::SPACE_SM))
                                    .child(
                                        badge(&theme, self.count.to_string())
                                            .bg(theme.accent_strong)
                                            .text_color(theme.on_accent),
                                    ),
                            )
                        }),
                )
            })
    }
}

impl Shell {
    /// Forget what was dragged once the drag is over; gpui does not say when it is cancelled.
    pub(crate) fn tick_anime_drag(&mut self, cx: &mut Context<Self>) {
        if !cx.has_active_drag() && self.state.read(cx).dragged.is_some() {
            self.state.update(cx, |s, cx| {
                s.dragged = None;
                cx.notify();
            });
        }
    }

    /// Make a status row take the dragged anime. While `dragging`, the rows that would change
    /// something stand out as places to drop on.
    pub(crate) fn drop_status(
        &self,
        el: Stateful<gpui::Div>,
        theme: &Theme,
        group: ListGroup,
        dragging: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let takes = self.state.read(cx).takes_drag(group);
        // The tint of a set filter pill: these rows wait for something.
        let lit = theme
            .accent
            .opacity(if theme.is_dark() { 0.14 } else { 0.09 });
        let (over, text) = (theme.accent_wash, theme.text);
        el.when(dragging && takes, |el| el.bg(lit).text_color(text))
            .when(takes, |el| {
                el.drag_over::<AnimeDrag>(move |s, _, _, _| s.bg(over))
                    .on_drop(cx.listener(move |this, _: &AnimeDrag, _, cx| {
                        this.state.update(cx, |s, cx| {
                            if let Some(d) = s.dragged.take() {
                                s.move_to_group(&d.animes, group, cx);
                            }
                        });
                    }))
            })
    }

    /// The statuses as a card beside the page, while an anime is dragged and the sidebar does
    /// not show them.
    pub(crate) fn render_drop_shelf(
        &self,
        theme: &Theme,
        sidebar_w: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.state.read(cx);
        if !state.dragging(window, cx) || !(self.sidebar_rail || state.sidebar_collapsed) {
            return None;
        }
        let from_x = f32::from(state.dragged.as_ref()?.from.x);
        let rows = ListGroup::ALL.map(|group| {
            let id = SharedString::from(format!("drop-{}", group.name()));
            let row = nav_row(theme, id, None, group.name(), false, false);
            self.drop_status(row, theme, group, true, cx)
        });
        let gap = px(layout::SPACE_LG);
        Some(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .map(|el| {
                    if shelf_on_left(from_x, sidebar_w) {
                        el.left(px(sidebar_w) + gap)
                    } else {
                        el.right(gap)
                    }
                })
                .flex()
                .items_center()
                .child(frosted(
                    layout::CARD_RADIUS,
                    popover_card(theme).occlude().w(px(SHELF_W)).children(rows),
                ))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::point;

    #[test]
    fn a_slipped_click_is_not_a_drag() {
        let from = point(px(100.0), px(100.0));
        assert!(!moved(from, point(px(103.0), px(104.0))));
        assert!(moved(from, point(px(100.0), px(107.0))));
    }

    #[test]
    fn the_shelf_stays_clear_of_where_the_drag_began() {
        assert!(!shelf_on_left(120.0, 52.0));
        assert!(!shelf_on_left(260.0, 52.0));
        assert!(shelf_on_left(500.0, 52.0));
    }
}
