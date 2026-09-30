//! The root view: titlebar, animated sidebar, inset content card, status strip.

use gpui::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    MouseButton, NavigationDirection, ParentElement as _, Pixels, Point, Render, ScrollHandle,
    SharedString, Styled as _, UniformListScrollHandle, Window, div, point,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_core::AnimeId;
use seiton_ui::motion::{Animated, COLLAPSE, RESIZE};
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::UI_FONT;

use crate::actions::{GoBack, GoForward, OpenSearch, OpenSettings, SHELL_CONTEXT, ToggleSidebar};
use crate::chrome::Frame;
use crate::nav::Page;
use crate::sidebar::LIST_CHILDREN_HEIGHT;
use crate::state::AppState;

pub struct Shell {
    pub(crate) state: Entity<AppState>,
    focus: FocusHandle,
    sidebar_width: Animated,
    list_height: Animated,
    /// Page seen by the last render (`None` before the first, so its load hook runs).
    last_page: Option<Page>,
    pub(crate) scroll: ScrollHandle,
    pub(crate) search: Entity<InputState>,
    pub(crate) titlebar_should_move: bool,
    /// Which select popover is open (by id), if any.
    pub(crate) select_open: Option<&'static str>,
    /// Lowercased text of the global search box (LIST-08 filter / search query).
    pub(crate) filter: SharedString,
    pub(crate) list_scroll: UniformListScrollHandle,
    pub(crate) selected: Option<AnimeId>,
    pub(crate) menu: Option<ContextMenu>,
    pub(crate) confirm: Option<Confirm>,
    pub(crate) pages: crate::pages::PageState,
}

/// Right-click menu for an anime (MEDIA-01).
#[derive(Clone, Debug)]
pub struct ContextMenu {
    pub anime: AnimeId,
    pub position: Point<Pixels>,
}

/// A pending confirmation (UI-12).
#[derive(Clone, Debug)]
pub enum Confirm {
    Remove { anime: AnimeId, title: SharedString },
    ClearQueue,
    ClearHistory,
}

impl Shell {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Re-render whenever navigation or badges change.
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        let (collapsed, expanded) = {
            let s = state.read(cx);
            (s.sidebar_collapsed, s.list_expanded)
        };
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter your list or search AniList")
        });
        cx.subscribe_in(
            &search,
            window,
            |this, input, ev: &InputEvent, _, cx| match ev {
                InputEvent::Change => {
                    this.filter = input.read(cx).value().to_lowercase().into();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.on_search_enter(cx),
                _ => {}
            },
        )
        .detach();
        Self {
            state,
            focus: cx.focus_handle(),
            sidebar_width: Animated::new(sidebar_target(collapsed), RESIZE),
            list_height: Animated::new(list_target(expanded), COLLAPSE),
            last_page: None,
            scroll: ScrollHandle::new(),
            search,
            titlebar_should_move: false,
            select_open: None,
            filter: SharedString::default(),
            list_scroll: UniformListScrollHandle::new(),
            selected: None,
            menu: None,
            confirm: None,
            pages: crate::pages::PageState::new(window, cx),
        }
    }

    /// Give the shell keyboard focus so its actions and shortcuts dispatch.
    pub fn focus(&self, window: &mut Window, cx: &mut gpui::App) {
        window.focus(&self.focus, cx);
    }
}

fn sidebar_target(collapsed: bool) -> f32 {
    if collapsed {
        0.0
    } else {
        layout::SIDEBAR_WIDTH
    }
}

fn list_target(expanded: bool) -> f32 {
    if expanded { LIST_CHILDREN_HEIGHT } else { 0.0 }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let frame = Frame::resolve(window);
        let reduced = cx.reduce_motion();

        // Drive the tweens from state; keep frames coming while any is moving.
        let (collapsed, expanded, page) = {
            let s = self.state.read(cx);
            (s.sidebar_collapsed, s.list_expanded, s.page())
        };
        self.sidebar_width
            .set_target(sidebar_target(collapsed), reduced);
        self.list_height.set_target(list_target(expanded), reduced);
        let (sidebar_w, sidebar_moving) = self.sidebar_width.value(reduced);
        let (list_h, list_moving) = self.list_height.value(reduced);
        if sidebar_moving || list_moving {
            window.request_animation_frame();
        }
        if Some(page) != self.last_page {
            self.last_page = Some(page);
            self.scroll.set_offset(point(px(0.0), px(0.0)));
            self.select_open = None;
            self.menu = None;
            self.on_page_changed(page, window, cx);
        }

        let sidebar = div()
            .h_full()
            .flex_none()
            .overflow_hidden()
            .w(px(sidebar_w))
            .pt(px(layout::TITLEBAR_HEIGHT))
            .child(self.render_sidebar_body(list_h, cx));

        // The content card is inset from the window edge and floats over glass.
        let card = div()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.bg)
            .child(self.render_page(window, cx));

        let main = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .pt(px(layout::TITLEBAR_HEIGHT))
            .pr(px(8.0))
            .when(collapsed, |el| el.pl(px(8.0)))
            .child(card)
            .child(crate::status::status_strip(&theme, self.state.read(cx)));

        div()
            .id("shell-root")
            .key_context(SHELL_CONTEXT)
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .bg(theme.glass())
            .text_color(theme.text)
            .font_family(UI_FONT)
            .text_size(px(layout::TEXT_BODY))
            .when(frame.corner_radius() > 0.0, |el| {
                el.rounded(px(frame.corner_radius())).overflow_hidden()
            })
            .on_action(cx.listener(|this, _: &GoBack, _, cx| {
                this.state.update(cx, |s, cx| s.go_back(cx));
            }))
            .on_action(cx.listener(|this, _: &GoForward, _, cx| {
                this.state.update(cx, |s, cx| s.go_forward(cx));
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.state.update(cx, |s, cx| s.toggle_sidebar(cx));
            }))
            .on_action(cx.listener(|this, _: &OpenSearch, _, cx| {
                this.state.update(cx, |s, cx| s.navigate(Page::Search, cx));
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                this.state
                    .update(cx, |s, cx| s.navigate(Page::Settings, cx));
            }))
            // Mouse back/forward buttons (XBUTTON1/2).
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, _, cx| this.state.update(cx, |s, cx| s.go_back(cx))),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, _, cx| this.state.update(cx, |s, cx| s.go_forward(cx))),
            )
            .child(sidebar)
            .child(main)
            .child(self.render_titlebar(frame, window, cx))
            .children(self.render_menu(window, cx))
            .children(self.render_dialog(window, cx))
            .children(Self::render_resize_borders(frame))
    }
}
