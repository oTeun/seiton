//! The animated collapsible sidebar (NAV-01).

use gpui::{
    AnyElement, Context, Div, ElementId, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use seiton_ui::badge::{badge, badge_accent};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::{Theme, layout, wash};
use seiton_ui::typography::ui_size;

use crate::nav::{ListGroup, Page};
use crate::shell::Shell;

const ROW_HEIGHT: f32 = 30.0;
const ROW_GAP: f32 = 2.0;

/// Full height of the expanded status-children block.
pub const LIST_CHILDREN_HEIGHT: f32 = ListGroup::ALL.len() as f32 * (ROW_HEIGHT + ROW_GAP);

/// A sidebar row: icon, label, optional trailing element. Active rows carry the
/// selected wash; others wash on hover. Rows are keyboard controls with an accessible
/// name (#14).
fn nav_row(
    theme: &Theme,
    id: impl Into<ElementId>,
    glyph: Option<Icon>,
    label: impl Into<SharedString>,
    active: bool,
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
        .rounded(px(8.0))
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
        .child(match glyph {
            Some(glyph) => icon(glyph)
                .text_color(if active { text } else { theme.text_muted })
                .into_any_element(),
            // Children align their labels with the parent's label column.
            None => div().w(px(16.0)).flex_none().into_any_element(),
        })
        .child(div().flex_1().min_w_0().truncate().child(label))
}

impl Shell {
    /// The sidebar body at its full fixed width; the caller clips it to the
    /// animated outer width so content slides rather than reflows.
    pub(crate) fn render_sidebar_body(
        &mut self,
        list_height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let state = self.state.read(cx);
        let page = state.page();
        let counts = state.list_counts;
        let queue_len = state.queue_len;
        let torrent_badge = state.torrent.pending_downloads();
        let in_list = matches!(page, Page::AnimeList(_));
        let list_expanded = state.list_expanded;

        let simple = |id: &'static str,
                      glyph: Icon,
                      label: &'static str,
                      target: Page,
                      cx: &mut Context<Self>| {
            nav_row(&theme, id, Some(glyph), label, page == target)
                .on_click(cx.listener(move |this, _, _, cx| this.go_to(target, cx)))
        };

        let list_children = ListGroup::ALL.map(|group| {
            let target = Page::AnimeList(group);
            nav_row(&theme, group.name(), None, group.name(), page == target)
                .child(badge(&theme, counts[group as usize].to_string()))
                .on_click(cx.listener(move |this, _, _, cx| this.go_to(target, cx)))
        });

        let list_header = nav_row(
            &theme,
            "nav-anime-list",
            Some(Icon::List),
            "Anime List",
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
                    s.navigate(Page::AnimeList(ListGroup::Watching), cx);
                }
            })
        }));

        div()
            .w(px(self.state.read(cx).sidebar_width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(ROW_GAP))
            .px(px(8.0))
            .pb(px(8.0))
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
                .rounded(px(8.0))
                .cursor_pointer()
                .text_color(if active { text } else { theme.text_muted })
                .when(active, |el| el.bg(theme.selected_bg()))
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
            _ => Page::AnimeList(ListGroup::Watching),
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
