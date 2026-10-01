//! Window chrome: the unified 38 px titlebar, caption buttons per platform, and
//! the Linux client-side-decoration resize strips.

use gpui::{
    AnyElement, Decorations, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, WindowControlArea,
    div, prelude::FluentBuilder as _, px,
};
use seiton_ui::button::icon_button;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::{Theme, layout};

use crate::shell::Shell;

const WINDOWS_CAPTION_WIDTH: f32 = 36.0;
/// Clears the macOS traffic lights (14 px inset + three 14 px buttons + gaps).
const MAC_TRAFFIC_LIGHT_SPACER: f32 = 78.0;

/// Window-state facts the chrome depends on, resolved once per frame.
#[derive(Clone, Copy)]
pub struct Frame {
    /// Linux CSD: which edges are free (not tiled/maximized): top, bottom, left, right.
    edges: [bool; 4],
    /// Linux CSD is in force: we draw caption buttons and resize strips.
    pub client_decorated: bool,
}

impl Frame {
    pub fn resolve(window: &Window) -> Self {
        match window.window_decorations() {
            Decorations::Client { tiling } if cfg!(target_os = "linux") => Self {
                edges: [!tiling.top, !tiling.bottom, !tiling.left, !tiling.right],
                client_decorated: true,
            },
            _ => Self {
                edges: [false; 4],
                client_decorated: false,
            },
        }
    }

    /// A floating (untiled, unmaximized) CSD window rounds its corners.
    pub fn corner_radius(&self) -> f32 {
        if self.client_decorated && self.edges.iter().all(|free| *free) {
            layout::LINUX_WINDOW_RADIUS
        } else {
            0.0
        }
    }
}

impl Shell {
    /// The titlebar overlay: drag strip, nav cluster on the left, caption
    /// buttons on the right. It floats above the sidebar and content card.
    pub(crate) fn render_titlebar(
        &mut self,
        frame: Frame,
        window: &Window,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let state = self.state.read(cx);
        let (can_back, can_forward) = (state.can_go_back(), state.can_go_forward());

        let cluster = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .pt(px(layout::TITLEBAR_TOP_PAD))
            .pl(px(10.0))
            .when(cfg!(target_os = "macos"), |el| {
                el.child(
                    div()
                        .w(px(MAC_TRAFFIC_LIGHT_SPACER))
                        .h(px(24.0))
                        .flex_none(),
                )
            })
            .child(
                icon_button(&theme, Icon::SidebarLeft, true)
                    .id("titlebar-sidebar-toggle")
                    .tooltip(text_tooltip("Toggle sidebar"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |s, cx| s.toggle_sidebar(cx));
                    })),
            )
            .child(
                icon_button(&theme, Icon::ArrowLeft, can_back)
                    .id("titlebar-back")
                    .when(can_back, |el| {
                        el.tooltip(text_tooltip("Back"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.go_back(cx));
                            }))
                    }),
            )
            .child(
                icon_button(&theme, Icon::ArrowRight, can_forward)
                    .id("titlebar-forward")
                    .when(can_forward, |el| {
                        el.tooltip(text_tooltip("Forward")).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.go_forward(cx));
                            },
                        ))
                    }),
            )
            // NAV-05: the global search box (filters the list, Enter searches AniList).
            .child(
                div()
                    .id("titlebar-search")
                    .occlude()
                    .ml(px(12.0))
                    .w(px(320.0))
                    .child(
                        seiton_ui::input::search_field(&theme, &self.search)
                            .child(self.search_clear_button(&theme, cx)),
                    ),
            );

        div()
            .id("titlebar")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(layout::TITLEBAR_HEIGHT))
            .flex()
            .flex_row()
            .items_start()
            .justify_between()
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.titlebar_should_move = true),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.titlebar_should_move = false),
            )
            .on_mouse_down_out(cx.listener(|this, _, _, _| this.titlebar_should_move = false))
            // Hand the drag to the compositor only while the button is held.
            .on_mouse_move(
                cx.listener(|this, event: &gpui::MouseMoveEvent, window, _| {
                    if this.titlebar_should_move && event.pressed_button == Some(MouseButton::Left)
                    {
                        this.titlebar_should_move = false;
                        window.start_window_move();
                    }
                }),
            )
            .on_click(|event, window, _| {
                if event.click_count() == 2 {
                    if cfg!(target_os = "macos") {
                        window.titlebar_double_click();
                    } else {
                        window.zoom_window();
                    }
                }
            })
            .child(cluster)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .h_full()
                    // NAV-11: AniList profile / stats links.
                    .child(self.render_profile_button(&theme, cx))
                    .child(self.render_caption_buttons(frame, window, &theme)),
            )
            .into_any_element()
    }

    /// Windows: native-hit-tested 36 px buttons. Linux CSD: self-drawn 24 px
    /// buttons with explicit handlers (gpui's control-area hit test is inert on
    /// Linux). macOS: the native traffic lights, nothing to draw.
    fn render_caption_buttons(&self, frame: Frame, window: &Window, theme: &Theme) -> AnyElement {
        let maximized = window.is_maximized();
        let max_icon = if maximized {
            Icon::WindowRestore
        } else {
            Icon::WindowMaximize
        };
        if cfg!(target_os = "windows") {
            div()
                .flex()
                .flex_row()
                .h_full()
                .child(windows_button(
                    "win-min",
                    Icon::WindowMinimize,
                    WindowControlArea::Min,
                    false,
                    theme,
                ))
                .child(windows_button(
                    "win-max",
                    max_icon,
                    WindowControlArea::Max,
                    false,
                    theme,
                ))
                .child(windows_button(
                    "win-close",
                    Icon::Close,
                    WindowControlArea::Close,
                    true,
                    theme,
                ))
                .into_any_element()
        } else if frame.client_decorated {
            let controls = window.window_controls();
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .pt(px(layout::TITLEBAR_TOP_PAD))
                .pr(px(10.0))
                .when(controls.minimize, |el| {
                    el.child(linux_button(
                        "linux-min",
                        Icon::WindowMinimize,
                        false,
                        theme,
                        |window| window.minimize_window(),
                    ))
                })
                .when(controls.maximize, |el| {
                    el.child(linux_button(
                        "linux-max",
                        max_icon,
                        false,
                        theme,
                        |window| window.zoom_window(),
                    ))
                })
                .child(linux_button(
                    "linux-close",
                    Icon::Close,
                    true,
                    theme,
                    |window| window.remove_window(),
                ))
                .into_any_element()
        } else {
            div().into_any_element()
        }
    }

    /// Invisible edge strips that turn presses into compositor resizes, the CSD
    /// contract on X11/Wayland. Mounted last so they sit above all content.
    pub(crate) fn render_resize_borders(frame: Frame) -> Vec<AnyElement> {
        use gpui::ResizeEdge as E;
        const EDGE: f32 = 6.0;
        const CORNER: f32 = 14.0;
        let [top, bottom, left, right] = frame.edges;
        let mut out = Vec::new();
        let mut strip = |el: gpui::Div, cursor: gpui::CursorStyle, edge: E| {
            out.push(
                el.cursor(cursor)
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        window.start_window_resize(edge);
                    })
                    .into_any_element(),
            );
        };
        use gpui::CursorStyle::{
            ResizeLeftRight, ResizeUpDown, ResizeUpLeftDownRight, ResizeUpRightDownLeft,
        };
        if top {
            strip(
                div()
                    .absolute()
                    .top_0()
                    .left(px(CORNER))
                    .right(px(CORNER))
                    .h(px(EDGE)),
                ResizeUpDown,
                E::Top,
            );
        }
        if bottom {
            strip(
                div()
                    .absolute()
                    .bottom_0()
                    .left(px(CORNER))
                    .right(px(CORNER))
                    .h(px(EDGE)),
                ResizeUpDown,
                E::Bottom,
            );
        }
        if left {
            strip(
                div()
                    .absolute()
                    .left_0()
                    .top(px(CORNER))
                    .bottom(px(CORNER))
                    .w(px(EDGE)),
                ResizeLeftRight,
                E::Left,
            );
        }
        if right {
            strip(
                div()
                    .absolute()
                    .right_0()
                    .top(px(CORNER))
                    .bottom(px(CORNER))
                    .w(px(EDGE)),
                ResizeLeftRight,
                E::Right,
            );
        }
        if top && left {
            strip(
                div().absolute().top_0().left_0().size(px(CORNER)),
                ResizeUpLeftDownRight,
                E::TopLeft,
            );
        }
        if top && right {
            strip(
                div().absolute().top_0().right_0().size(px(CORNER)),
                ResizeUpRightDownLeft,
                E::TopRight,
            );
        }
        if bottom && left {
            strip(
                div().absolute().bottom_0().left_0().size(px(CORNER)),
                ResizeUpRightDownLeft,
                E::BottomLeft,
            );
        }
        if bottom && right {
            strip(
                div().absolute().bottom_0().right_0().size(px(CORNER)),
                ResizeUpLeftDownRight,
                E::BottomRight,
            );
        }
        out
    }
}

/// A Windows caption target. `WindowControlArea` maps to HTMINBUTTON etc., so
/// Windows owns behaviour, including Snap Layouts.
fn windows_button(
    id: &'static str,
    glyph: Icon,
    area: WindowControlArea,
    close: bool,
    theme: &Theme,
) -> impl gpui::IntoElement {
    let red: gpui::Hsla = gpui::rgb(0xe81123).into();
    let (hover_bg, hover_fg) = if close {
        (red, gpui::white())
    } else {
        (theme.element_hover, theme.text)
    };
    div()
        .id(id)
        .group("caption")
        .w(px(WINDOWS_CAPTION_WIDTH))
        .h_full()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .hover(move |s| s.bg(hover_bg))
        .occlude()
        .window_control_area(area)
        .child(
            icon(glyph)
                .size(px(14.0))
                .text_color(theme.text_muted)
                .group_hover("caption", move |s| s.text_color(hover_fg)),
        )
}

/// A Linux caption button: 24 px, radius 6, explicit click handler.
fn linux_button(
    id: &'static str,
    glyph: Icon,
    close: bool,
    theme: &Theme,
    action: impl Fn(&mut Window) + 'static,
) -> impl gpui::IntoElement {
    let red: gpui::Hsla = gpui::rgb(0xe81123).into();
    let (hover_bg, hover_fg) = if close {
        (red, gpui::white())
    } else {
        (theme.element_hover, theme.text)
    };
    div()
        .id(id)
        .group("caption")
        .size(px(24.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(layout::CONTROL_RADIUS))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            action(window);
        })
        .child(
            icon(glyph)
                .size(px(14.0))
                .text_color(theme.text_muted)
                .group_hover("caption", move |s| s.text_color(hover_fg)),
        )
}
