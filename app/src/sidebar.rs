//! The animated collapsible sidebar (NAV-01).

use std::cell::Cell;

use gpui::{
    AnyElement, Context, Div, ElementId, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    canvas, div, prelude::FluentBuilder as _, px,
};
use seiton_ui::badge::{badge, badge_accent};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::{Theme, layout, wash};
use seiton_ui::typography::ui_size;

use crate::nav::{ListGroup, ListTab, Page};
use crate::shell::Shell;

const ROW_HEIGHT: f32 = 30.0;
const ROW_GAP: f32 = 2.0;

/// The row a page's selection sits on, counting Home as 0 and the list children (All, then
/// each status) as rows 2..=7 (the Anime List header between them never holds the
/// selection). `None`: the page has no row, or (Settings) sits below the flexible gap where
/// the slide can't reach.
fn sel_row(page: Page) -> Option<f32> {
    let n = ListTab::ALL.len() as f32;
    Some(match page {
        Page::Home => 0.0,
        Page::NowPlaying => 1.0,
        Page::AnimeList(tab) => 2.0 + tab.index() as f32,
        Page::Schedule => 2.0 + n,
        Page::Search => 3.0 + n,
        Page::Seasons => 4.0 + n,
        Page::History => 5.0 + n,
        Page::Statistics => 6.0 + n,
        Page::Library => 7.0 + n,
        Page::Torrents => 8.0 + n,
        _ => return None,
    })
}

/// Top of row `row` (fractional while the selection slides) when the status block is
/// `list_h` tall, so the slide follows the block as it opens or closes.
fn sel_y(row: f32, list_h: f32) -> f32 {
    let step = ROW_HEIGHT + ROW_GAP;
    let n = ListTab::ALL.len() as f32;
    let at = |k: f32| {
        if k < 2.0 {
            k * step
        } else if k < 2.0 + n {
            3.0 * step + (k - 2.0) * step
        } else {
            3.0 * step + list_h + ROW_GAP + (k - 2.0 - n) * step
        }
    };
    let lo = row.floor();
    let t = row - lo;
    at(lo) + (at(lo + 1.0) - at(lo)) * t
}

/// Where the sidebar body and its selected row were laid out on the last frame (window
/// coordinates). [`sel_y`] counts whole logical pixels, but at fractional display scales gpui
/// rounds each row and gap to device pixels (a 30 px row is 37 px at 125 %, not 37.5), so
/// lower rows sit a little above their computed spot. The indicator snaps to the measured row.
#[derive(Default)]
pub(crate) struct SidebarMeasure {
    body_top: Cell<Option<f32>>,
    active: Cell<Option<(Page, f32)>>,
    /// Extra frames asked for while `page`'s row had no measurement yet.
    waited: Cell<Option<(Page, u8)>>,
}

/// At most this many extra frames to measure a newly selected row, so a row that is never
/// laid out cannot keep the sidebar redrawing (no polling timers).
const MEASURE_FRAMES: u8 = 3;

impl SidebarMeasure {
    /// How far `page`'s row really sits from [`sel_y`]'s answer; `None` until it was measured.
    fn correction(&self, page: Page, row: f32, list_h: f32) -> Option<f32> {
        let body = self.body_top.get()?;
        let (measured, top) = self.active.get()?;
        (measured == page).then(|| top - body - sel_y(row, list_h))
    }

    /// Whether to ask for one more frame to measure `page`'s row (up to [`MEASURE_FRAMES`]).
    fn wait_for(&self, page: Page) -> bool {
        let n = match self.waited.get() {
            Some((p, n)) if p == page => n,
            _ => 0,
        };
        self.waited.set(Some((page, n.saturating_add(1))));
        n < MEASURE_FRAMES
    }
}

/// A layer that records the top of the element it fills.
fn record_top(slot: impl Fn(f32) + 'static) -> impl gpui::IntoElement {
    canvas(
        move |bounds, _, _| slot(f32::from(bounds.top())),
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// Full height of the expanded status-children block.
pub const LIST_CHILDREN_HEIGHT: f32 = ListTab::ALL.len() as f32 * (ROW_HEIGHT + ROW_GAP);

/// The accent tick on the selected row: "where you are" is accent, like progress.
pub(crate) fn sel_tick(theme: &Theme, row_height: f32) -> Div {
    div()
        .absolute()
        .left_0()
        .top(px((row_height - 14.0) / 2.0))
        .w(px(3.0))
        .h(px(14.0))
        .rounded_full()
        .bg(theme.accent)
}

/// A sidebar row: icon, label, optional trailing element. Active rows carry the
/// selected wash; others wash on hover. Rows are keyboard controls with an accessible
/// name (#14).
fn nav_row(
    theme: &Theme,
    id: impl Into<ElementId>,
    glyph: Option<Icon>,
    label: impl Into<SharedString>,
    active: bool,
    slide: bool,
) -> Stateful<Div> {
    let text = theme.text;
    let label: SharedString = label.into();
    seiton_ui::focus::control(div().id(id), theme)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .aria_selected(active)
        .h(px(ROW_HEIGHT))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .px(px(10.0))
        .rounded(px(layout::CONTROL_RADIUS))
        .text_size(ui_size(layout::TEXT_BODY))
        .cursor_pointer()
        .text_color(if active { text } else { theme.text_muted })
        // With `slide` the shared indicator draws the selected wash (MOTION.md 4.4).
        .when(active && !slide, |el| {
            el.relative()
                .bg(theme.selected_bg())
                .child(sel_tick(theme, ROW_HEIGHT))
        })
        .when(active, |el| el.font_weight(gpui::FontWeight::MEDIUM))
        .when(!active, |el| {
            el.hover(move |s| s.bg(wash(0.06)).text_color(text))
        })
        .child(match glyph {
            // Inherits the row's text colour so hover brightens the glyph too (#348).
            Some(glyph) => icon(glyph).into_any_element(),
            // Children align their labels with the parent's label column.
            None => div().w(px(16.0)).flex_none().into_any_element(),
        })
        .child(div().flex_1().min_w_0().truncate().child(label))
}

impl Shell {
    /// Advance the sliding selection (MOTION.md 4.4) towards `page`'s row; true while it
    /// moves. Called from `Shell::render` like the width and list-height tweens, so its
    /// frames come from the Shell and the cached sidebar body redraws with them (a frame
    /// requested from inside the cached body could leave the slide parked between rows).
    pub(crate) fn tick_sidebar_selection(
        &mut self,
        page: Page,
        list_height: f32,
        reduced: bool,
    ) -> bool {
        let row = sel_row(page)
            // A status row inside a closed block: nothing to point at.
            .filter(|_| !(matches!(page, Page::AnimeList(_)) && list_height < ROW_HEIGHT));
        let Some(row) = row else {
            self.sidebar_sel = None;
            return false;
        };
        let sel = self
            .sidebar_sel
            .get_or_insert_with(|| seiton_ui::motion::Animated::new(row, seiton_ui::motion::BASE));
        sel.set_target(row, reduced);
        sel.value(reduced).1
    }

    /// The selected wash as one element that slides from row to row when the page changes
    /// (MOTION.md 4.4). `None` when the page has no slidable row: its row draws the wash.
    fn sidebar_indicator(
        &self,
        page: Page,
        list_height: f32,
        window: &mut gpui::Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let (at, _) = self.sidebar_sel?.value(cx.reduce_motion());
        let row = sel_row(page)?;
        // Snap onto where the row really is; the first frame on a new row has no measurement
        // yet, so ask for one more (a few at most).
        let measure = &self.sidebar_measure;
        let fix = match measure.correction(page, row, list_height) {
            Some(fix) => {
                measure.waited.set(None);
                fix
            }
            None => {
                if measure.wait_for(page) {
                    window.request_animation_frame();
                }
                0.0
            }
        };
        Some(
            div()
                .absolute()
                .left(px(8.0))
                .right(px(8.0))
                .top(px(sel_y(at, list_height) + fix))
                .h(px(ROW_HEIGHT))
                .rounded(px(layout::CONTROL_RADIUS))
                .bg(Theme::of(cx).selected_bg())
                .child(sel_tick(Theme::of(cx), ROW_HEIGHT))
                .into_any_element(),
        )
    }

    /// The sidebar body at its full fixed width; the caller clips it to the
    /// animated outer width so content slides rather than reflows.
    pub(crate) fn render_sidebar_body(
        &mut self,
        list_height: f32,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let page = self.state.read(cx).page();
        let indicator = self.sidebar_indicator(page, list_height, window, cx);
        let slide = indicator.is_some();
        let state = self.state.read(cx);
        let counts = state.list_counts;
        let queue_len = state.queue_len;
        let torrent_badge = state.torrent.pending_downloads();
        let in_list = matches!(page, Page::AnimeList(_));
        let list_expanded = state.list_expanded;
        let measure = self.sidebar_measure.clone();
        // The selected row reports where it was laid out (see [`SidebarMeasure`]).
        let measured = |el: Stateful<Div>, target: Page| {
            let measure = measure.clone();
            el.when(slide && page == target, move |el| {
                el.relative().child(record_top(move |top| {
                    measure.active.set(Some((target, top)))
                }))
            })
        };

        let simple = |id: &'static str,
                      glyph: Icon,
                      label: &'static str,
                      target: Page,
                      cx: &mut Context<Self>| {
            measured(
                nav_row(&theme, id, Some(glyph), label, page == target, slide),
                target,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.go_to(target, cx)))
        };

        let list_children = ListTab::ALL.map(|tab| {
            let target = Page::AnimeList(tab);
            measured(
                nav_row(&theme, tab.name(), None, tab.name(), page == target, slide),
                target,
            )
            .child({
                // A count that changed flashes the accent (MOTION.md 4.7).
                let n = tab.count(&counts);
                let flash = seiton_ui::eased::flash_amount(
                    ElementId::NamedInteger("count-flash".into(), tab.index() as u64),
                    &n,
                    window,
                );
                badge(&theme, n.to_string())
                    .font_features(seiton_ui::typography::tabular())
                    .text_color(seiton_ui::hover::blend(
                        theme.text_muted,
                        theme.accent,
                        flash,
                    ))
            })
            .on_click(cx.listener(move |this, _, _, cx| this.go_to(target, cx)))
        });

        let list_header = nav_row(
            &theme,
            "nav-anime-list",
            Some(Icon::List),
            "Anime List",
            false,
            false,
        )
        // The group reads as "current" (bright text) while any status is open.
        .when(in_list, |el| el.text_color(theme.text))
        .child(
            icon(if list_expanded {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            })
            .size(px(14.0))
            .text_color(theme.text_faint),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.state.update(cx, |s, cx| {
                if matches!(s.page(), Page::AnimeList(_)) {
                    s.toggle_list_expanded(cx);
                } else {
                    s.navigate(Page::AnimeList(ListGroup::Watching.into()), cx);
                }
            })
        }));

        div()
            .w(px(self.state.read(cx).sidebar_width))
            .h_full()
            .relative()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(ROW_GAP))
            .px(px(8.0))
            .pb(px(8.0))
            .child({
                let measure = self.sidebar_measure.clone();
                record_top(move |top| measure.body_top.set(Some(top)))
            })
            .children(indicator)
            .child(simple("nav-home", Icon::Home, "Home", Page::Home, cx))
            .child(simple(
                "nav-now-playing",
                Icon::Play,
                "Now Playing",
                Page::NowPlaying,
                cx,
            ))
            .child(list_header)
            .child(
                div()
                    .h(px(list_height))
                    .flex_none()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(ROW_GAP))
                    .when(list_height > 0.0, |el| el.children(list_children)),
            )
            .child(simple(
                "nav-schedule",
                Icon::Calendar,
                "Schedule",
                Page::Schedule,
                cx,
            ))
            .child(simple(
                "nav-search",
                Icon::Search,
                "Search",
                Page::Search,
                cx,
            ))
            .child(simple(
                "nav-seasons",
                Icon::Grid,
                "Seasons",
                Page::Seasons,
                cx,
            ))
            .child(
                simple("nav-history", Icon::History, "History", Page::History, cx)
                    .when(queue_len > 0, |el| {
                        el.child(badge_accent(&theme, queue_len.to_string()))
                    }),
            )
            .child(simple(
                "nav-statistics",
                Icon::Star,
                "Statistics",
                Page::Statistics,
                cx,
            ))
            .child(simple(
                "nav-library",
                Icon::Folder,
                "Library",
                Page::Library,
                cx,
            ))
            .child(
                simple("nav-torrents", Icon::Magnet, "Torrents", Page::Torrents, cx)
                    .when(torrent_badge > 0, |el| {
                        el.child(badge_accent(&theme, torrent_badge.to_string()))
                    }),
            )
            .child(div().flex_1())
            .child(simple(
                "nav-settings",
                Icon::Settings,
                "Settings",
                Page::Settings,
                cx,
            ))
            .into_any_element()
    }

    /// The icon rail on narrow windows (UX.md N3): one icon per page with its name as a
    /// tooltip; the list statuses fold into the Anime List icon and badges become dots.
    pub(crate) fn render_sidebar_rail(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let state = self.state.read(cx);
        let page = state.page();
        let queue_len = state.queue_len;
        let torrent_badge = state.torrent.pending_downloads();
        let rail_row = |id: &'static str,
                        glyph: Icon,
                        label: &'static str,
                        target: Page,
                        active: bool,
                        dot: bool,
                        cx: &mut Context<Self>| {
            let text = theme.text;
            seiton_ui::focus::control(div().id(id), &theme)
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(label))
                .aria_selected(active)
                .relative()
                .size(px(36.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(layout::CONTROL_RADIUS))
                .cursor_pointer()
                .text_color(if active { text } else { theme.text_muted })
                .when(active, |el| {
                    el.bg(theme.selected_bg()).child(sel_tick(&theme, 36.0))
                })
                .when(!active, |el| {
                    el.hover(move |s| s.bg(wash(0.06)).text_color(text))
                })
                .child(icon(glyph))
                .when(dot, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(7.0))
                            .right(px(7.0))
                            .size(px(6.0))
                            .rounded_full()
                            .bg(theme.accent),
                    )
                })
                .tooltip(seiton_ui::dialog::text_tooltip(label))
                .on_click(cx.listener(move |this, _, _, cx| this.go_to(target, cx)))
        };
        let in_list = matches!(page, Page::AnimeList(_));
        let list_target = match page {
            Page::AnimeList(g) => Page::AnimeList(g),
            _ => Page::AnimeList(ListGroup::Watching.into()),
        };
        div()
            .w(px(layout::RAIL_WIDTH))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(ROW_GAP + 2.0))
            .pb(px(8.0))
            .child(rail_row(
                "rail-home",
                Icon::Home,
                "Home",
                Page::Home,
                page == Page::Home,
                false,
                cx,
            ))
            .child(rail_row(
                "rail-now-playing",
                Icon::Play,
                "Now Playing",
                Page::NowPlaying,
                page == Page::NowPlaying,
                false,
                cx,
            ))
            .child(rail_row(
                "rail-list",
                Icon::List,
                "Anime List",
                list_target,
                in_list,
                false,
                cx,
            ))
            .child(rail_row(
                "rail-schedule",
                Icon::Calendar,
                "Schedule",
                Page::Schedule,
                page == Page::Schedule,
                false,
                cx,
            ))
            .child(rail_row(
                "rail-search",
                Icon::Search,
                "Search",
                Page::Search,
                page == Page::Search,
                false,
                cx,
            ))
            .child(rail_row(
                "rail-seasons",
                Icon::Grid,
                "Seasons",
                Page::Seasons,
                page == Page::Seasons,
                false,
                cx,
            ))
            .child(rail_row(
                "rail-history",
                Icon::History,
                "History",
                Page::History,
                page == Page::History,
                queue_len > 0,
                cx,
            ))
            .child(rail_row(
                "rail-statistics",
                Icon::Star,
                "Statistics",
                Page::Statistics,
                page == Page::Statistics,
                false,
                cx,
            ))
            .child(rail_row(
                "rail-library",
                Icon::Folder,
                "Library",
                Page::Library,
                page == Page::Library,
                false,
                cx,
            ))
            .child(rail_row(
                "rail-torrents",
                Icon::Magnet,
                "Torrents",
                Page::Torrents,
                page == Page::Torrents,
                torrent_badge > 0,
                cx,
            ))
            .child(div().flex_1())
            .child(rail_row(
                "rail-settings",
                Icon::Settings,
                "Settings",
                Page::Settings,
                page == Page::Settings,
                false,
                cx,
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_rows_follow_the_status_block() {
        let step = ROW_HEIGHT + ROW_GAP;
        assert_eq!(sel_y(sel_row(Page::Home).unwrap(), 0.0), 0.0);
        // The status block: All, then Watching.
        let all = sel_row(Page::AnimeList(ListTab::All)).unwrap();
        assert_eq!(sel_y(all, LIST_CHILDREN_HEIGHT), 3.0 * step);
        let watching = sel_row(Page::AnimeList(ListGroup::Watching.into())).unwrap();
        assert_eq!(sel_y(watching, LIST_CHILDREN_HEIGHT), 4.0 * step);
        let schedule = sel_row(Page::Schedule).unwrap();
        // Closed block: Schedule sits right under the Anime List header.
        assert_eq!(sel_y(schedule, 0.0), 3.0 * step + ROW_GAP);
        assert_eq!(
            sel_y(schedule, LIST_CHILDREN_HEIGHT),
            3.0 * step + LIST_CHILDREN_HEIGHT + ROW_GAP
        );
        // Halfway between Home and Now Playing.
        assert_eq!(sel_y(0.5, 0.0), step / 2.0);
        assert_eq!(sel_row(Page::Settings), None);
    }
}
