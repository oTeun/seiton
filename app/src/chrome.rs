//! Window chrome: the unified 38 px titlebar, caption buttons per platform, and
//! the Linux client-side-decoration resize strips.

use gpui::{
    AnyElement, Decorations, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, WindowButton,
    WindowButtonLayout, WindowControlArea, div, prelude::FluentBuilder as _, px,
};
use seiton_ui::button::icon_button_faded;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::hover::{blend, fade_wash, hover_amount, hover_listener};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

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
    /// The titlebar's "Search or jump" box (UX.md N4): a button that looks like a field and
    /// opens the command palette.
    fn render_search_launcher(&self, theme: &Theme, cx: &mut gpui::Context<Self>) -> AnyElement {
        let keys = crate::keymap::Keymap::of(cx)
            .keys_for("seiton::ToggleCommandPalette")
            .first()
            .map(|k| crate::keymap::display_parts(k))
            .unwrap_or_default();
        let palette_open = self.palette_open();
        seiton_ui::focus::control(div(), theme)
            .id("titlebar-search")
            .occlude()
            .ml(px(12.0))
            .w(px(320.0))
            .h(px(28.0))
            .px(px(8.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .rounded(px(layout::CONTROL_RADIUS))
            .border_1()
            .border_color(seiton_ui::theme::hairline(0.08))
            .bg(seiton_ui::theme::ink(0.04))
            .cursor_pointer()
            .hover(|s| s.bg(seiton_ui::theme::ink(0.07)))
            .child(
                icon(Icon::Search)
                    .size(px(14.0))
                    .text_color(theme.text_faint),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_faint)
                    .child("Search or jump"),
            )
            .child(seiton_ui::palette::key_combo(theme, &keys))
            // No tooltip over the palette it opened.
            .when(!palette_open, |el| {
                el.tooltip(text_tooltip(
                    "Anime, pages and commands; Enter searches AniList",
                ))
            })
            .on_click(cx.listener(|this, _, window, cx| {
                if !this.palette_open() {
                    this.toggle_palette(window, cx);
                }
            }))
            .into_any_element()
    }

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
            .children(self.render_caption_side(CaptionSide::Left, frame, window, &theme, cx))
            .child(
                titlebar_button(
                    &theme,
                    Icon::SidebarLeft,
                    true,
                    "titlebar-sidebar-toggle",
                    window,
                    cx,
                )
                .tooltip(text_tooltip("Toggle sidebar"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, cx| s.toggle_sidebar(cx));
                })),
            )
            .child(
                titlebar_button(
                    &theme,
                    Icon::ArrowLeft,
                    can_back,
                    "titlebar-back",
                    window,
                    cx,
                )
                .when(can_back, |el| {
                    el.tooltip(text_tooltip("Back"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |s, cx| s.go_back(cx));
                        }))
                }),
            )
            .child(
                titlebar_button(
                    &theme,
                    Icon::ArrowRight,
                    can_forward,
                    "titlebar-forward",
                    window,
                    cx,
                )
                .when(can_forward, |el| {
                    el.tooltip(text_tooltip("Forward"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |s, cx| s.go_forward(cx));
                        }))
                }),
            )
            // UX.md N4: one stable "Search or jump" launcher. It opens the palette, which finds
            // anime, pages and commands and hands the text to AniList; each page's own filter
            // field sits in its toolbar.
            .child(self.render_search_launcher(&theme, cx));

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
                    .child(self.render_profile_button(&theme, window, cx))
                    // NAV-04: the main menu.
                    .child(self.render_main_menu(&theme, window, cx))
                    .children(self.render_caption_side(
                        CaptionSide::Right,
                        frame,
                        window,
                        &theme,
                        cx,
                    )),
            )
            .into_any_element()
    }

    /// One side of the caption buttons. Windows: native-hit-tested 36 px buttons on
    /// the right. Linux CSD: self-drawn 24 px buttons with explicit handlers (gpui's
    /// control-area hit test is inert on Linux), placed and ordered by the desktop's
    /// `button-layout` (UI-11). macOS: the native traffic lights, nothing to draw.
    fn render_caption_side(
        &self,
        side: CaptionSide,
        frame: Frame,
        window: &Window,
        theme: &Theme,
        cx: &gpui::App,
    ) -> Option<AnyElement> {
        let max_icon = if window.is_maximized() {
            Icon::WindowRestore
        } else {
            Icon::WindowMaximize
        };
        if cfg!(target_os = "windows") {
            if side == CaptionSide::Left {
                return None;
            }
            let button =
                |id, glyph, area, close| windows_button(id, glyph, area, close, theme, window, cx);
            return Some(
                div()
                    .flex()
                    .flex_row()
                    .h_full()
                    .child(button(
                        "win-min",
                        Icon::WindowMinimize,
                        WindowControlArea::Min,
                        false,
                    ))
                    .child(button("win-max", max_icon, WindowControlArea::Max, false))
                    .child(button(
                        "win-close",
                        Icon::Close,
                        WindowControlArea::Close,
                        true,
                    ))
                    .into_any_element(),
            );
        }
        if !frame.client_decorated {
            return None;
        }
        let controls = window.window_controls();
        let (left, right) = caption_sides(cx.button_layout(), controls.minimize, controls.maximize);
        let buttons = if side == CaptionSide::Left {
            left
        } else {
            right
        };
        if buttons.is_empty() {
            return None;
        }
        let row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .pt(px(layout::TITLEBAR_TOP_PAD));
        // The left group sits inside the nav cluster (which already pads the window
        // edge), so it only needs a gap before the sidebar toggle.
        let row = match side {
            CaptionSide::Left => row.mr(px(8.0)),
            CaptionSide::Right => row.pr(px(10.0)),
        };
        Some(
            row.children(buttons.into_iter().map(|button| {
                let id = match button {
                    WindowButton::Minimize => "linux-min",
                    WindowButton::Maximize => "linux-max",
                    WindowButton::Close => "linux-close",
                };
                let hover = (hover_amount(id, window, cx), hover_listener(id, window));
                match button {
                    WindowButton::Minimize => {
                        let state = self.state.clone();
                        linux_button(
                            id,
                            Icon::WindowMinimize,
                            false,
                            theme,
                            hover,
                            move |window, cx| crate::desktop::minimize_window(&state, window, cx),
                        )
                    }
                    WindowButton::Maximize => {
                        linux_button(id, max_icon, false, theme, hover, |window, _| {
                            window.zoom_window()
                        })
                    }
                    WindowButton::Close => {
                        let state = self.state.clone();
                        linux_button(id, Icon::Close, true, theme, hover, move |window, cx| {
                            crate::desktop::close_window(&state, window, cx)
                        })
                    }
                }
            }))
            .into_any_element(),
        )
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

/// Which side of the titlebar a caption-button group is drawn on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptionSide {
    Left,
    Right,
}

/// The Linux caption buttons per side, in order. `layout` is the desktop's
/// `button-layout` (GNOME `org.gnome.desktop.wm.preferences`), which gpui reads
/// from the XDG settings portal off the UI thread and keeps current; without one
/// we fall back to minimize, maximize, close on the right. Buttons the compositor
/// cannot honour are dropped. Close is never forced back: a layout without it
/// (`"appmenu:minimize"`) is the user's choice, as in GTK apps. A string with no
/// valid buttons at all (`"appmenu:"`) does not parse, so it gets the default.
fn caption_sides(
    layout: Option<WindowButtonLayout>,
    minimize: bool,
    maximize: bool,
) -> (Vec<WindowButton>, Vec<WindowButton>) {
    use WindowButton::{Close, Maximize, Minimize};
    let (left, right) = match layout {
        Some(layout) => (layout.left, layout.right),
        None => ([None; 3], [Some(Minimize), Some(Maximize), Some(Close)]),
    };
    let keep = |side: [Option<WindowButton>; 3]| -> Vec<WindowButton> {
        side.into_iter()
            .flatten()
            .filter(|b| match b {
                Minimize => minimize,
                Maximize => maximize,
                Close => true,
            })
            .collect()
    };
    (keep(left), keep(right))
}

/// A titlebar icon button whose wash fades with Zeron's hover fade.
pub(crate) fn titlebar_button(
    theme: &Theme,
    glyph: Icon,
    enabled: bool,
    id: &'static str,
    window: &Window,
    cx: &gpui::App,
) -> gpui::Stateful<gpui::Div> {
    icon_button_faded(theme, glyph, enabled, hover_amount(id, window, cx))
        .id(id)
        .on_hover(hover_listener(id, window))
}

/// A Windows caption target. `WindowControlArea` maps to HTMINBUTTON etc., so
/// Windows owns behaviour, including Snap Layouts.
fn windows_button(
    id: &'static str,
    glyph: Icon,
    area: WindowControlArea,
    close: bool,
    theme: &Theme,
    window: &Window,
    cx: &gpui::App,
) -> impl gpui::IntoElement {
    let hover = hover_amount(id, window, cx);
    let (hover_bg, hover_fg) = caption_hover_colors(close, theme);
    div()
        .id(id)
        .w(px(WINDOWS_CAPTION_WIDTH))
        .h_full()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .bg(fade_wash(hover_bg, hover))
        .on_hover(hover_listener(id, window))
        .occlude()
        .window_control_area(area)
        .child(
            icon(glyph)
                .size(px(14.0))
                .text_color(blend(theme.text_muted, hover_fg, hover)),
        )
}

/// Wash and glyph color of a hovered caption button: red for close.
fn caption_hover_colors(close: bool, theme: &Theme) -> (gpui::Hsla, gpui::Hsla) {
    if close {
        (gpui::rgb(0xe81123).into(), gpui::white())
    } else {
        (theme.element_hover, theme.text)
    }
}

/// A Linux caption button: 24 px, radius 6, explicit click handler.
fn linux_button(
    id: &'static str,
    glyph: Icon,
    close: bool,
    theme: &Theme,
    (hover, listener): (f32, impl Fn(&bool, &mut Window, &mut gpui::App) + 'static),
    action: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> gpui::AnyElement {
    let (hover_bg, hover_fg) = caption_hover_colors(close, theme);
    div()
        .id(id)
        .size(px(24.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(layout::CONTROL_RADIUS))
        .cursor_pointer()
        .bg(fade_wash(hover_bg, hover))
        .on_hover(listener)
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            action(window, cx);
        })
        .child(
            icon(glyph)
                .size(px(14.0))
                .text_color(blend(theme.text_muted, hover_fg, hover)),
        )
        .into_any_element()
}

// ---- NAV-04: main menu ---------------------------------------------------------------------

const MAIN_MENU: &str = "main-menu";
/// Where Help (F1) points: the README on GitHub.
pub const HELP_URL: &str = "https://github.com/oTeun/seiton#readme";
const SOURCE_URL: &str = "https://github.com/oTeun/seiton";

/// Display text of the first key bound to `action` (`"Synchronize"` -> `"Ctrl+S"`).
fn shortcut_hint(action: &str, cx: &gpui::App) -> Option<String> {
    if !cx.has_global::<crate::keymap::Keymap>() {
        return None;
    }
    crate::keymap::Keymap::of(cx)
        .keys_for(&format!("{}{action}", crate::keymap::NAMESPACE))
        .first()
        .map(|k| crate::keymap::display(k))
}

impl Shell {
    /// The titlebar main menu (NAV-04): Synchronize, the detection and sync switches,
    /// updates, settings, help, about and exit.
    fn render_main_menu(
        &mut self,
        theme: &Theme,
        window: &Window,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        use gpui::SharedString;
        use seiton_ui::menu::{float, menu_row, menu_separator, popover_card};
        use seiton_ui::toggle::toggle_switch;

        let open = self.select_open == Some(MAIN_MENU);
        let menu =
            open.then(|| {
                let (detection, sync) = {
                    let s = &self.state.read(cx).settings;
                    (s.recognition.detection_enabled, s.account.sync_enabled)
                };
                let checking = matches!(
                    cx.try_global::<crate::system::SystemState>()
                        .map(|g| &g.update),
                    Some(crate::system::UpdateStatus::Checking)
                );
                let label_el = |label: &str| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(label.to_string()))
                };
                let row = |id: &'static str, glyph: Icon, label: &str, hint: Option<String>| {
                    menu_row(theme, false)
                        .id(id)
                        .child(icon(glyph).size(px(14.0)).text_color(theme.text_muted))
                        .child(label_el(label))
                        .when_some(hint, |el, hint| {
                            el.child(
                                div()
                                    .flex_none()
                                    .text_size(ui_size(layout::TEXT_SMALL))
                                    .text_color(theme.text_faint)
                                    .child(hint),
                            )
                        })
                };
                let switch_row = |id: &'static str, glyph: Icon, label: &str, on: bool| {
                    menu_row(theme, false)
                        .id(id)
                        .child(icon(glyph).size(px(14.0)).text_color(theme.text_muted))
                        .child(label_el(label))
                        .child(toggle_switch(
                            theme,
                            SharedString::from(format!("{id}-switch")),
                            on,
                        ))
                };
                let card =
                    popover_card(theme)
                        .w(px(260.0))
                        .child(
                            row(
                                "mm-sync",
                                Icon::Sync,
                                "Synchronize",
                                shortcut_hint("Synchronize", cx),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.select_open = None;
                                this.state.read(cx).services.sync.synchronize();
                                cx.notify();
                            })),
                        )
                        .child(menu_separator())
                        .child(
                            switch_row("mm-detection", Icon::Play, "Playback detection", detection)
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_detection(cx))),
                        )
                        .child(
                            switch_row("mm-autosync", Icon::Cloud, "Send updates to AniList", sync)
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_auto_sync(cx))),
                        )
                        .child(menu_separator())
                        .child(
                            row(
                                "mm-updates",
                                Icon::Bell,
                                if checking {
                                    "Checking for updates..."
                                } else {
                                    "Check for updates"
                                },
                                None,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.select_open = None;
                                let state = this.state.clone();
                                crate::system::check_for_updates(&state, true, cx);
                                cx.notify();
                            })),
                        )
                        .child(
                            row(
                                "mm-settings",
                                Icon::Settings,
                                "Settings",
                                shortcut_hint("OpenSettings", cx),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.select_open = None;
                                this.state
                                    .update(cx, |s, cx| s.navigate(crate::nav::Page::Settings, cx));
                            })),
                        )
                        .child(
                            row("mm-help", Icon::Info, "Help", shortcut_hint("OpenHelp", cx))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.select_open = None;
                                    cx.open_url(HELP_URL);
                                    cx.notify();
                                })),
                        )
                        .child(row("mm-about", Icon::Star, "About Seiton", None).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.select_open = None;
                                this.about_open = true;
                                cx.notify();
                            }),
                        ))
                        .child(menu_separator())
                        .child(
                            row("mm-exit", Icon::Close, "Exit", shortcut_hint("Quit", cx))
                                .on_click(|_, _, cx| cx.quit()),
                        );
                float("main-menu-in", card, 36.0, Shell::dismiss_select(cx))
            });
        div()
            .relative()
            .pt(px(layout::TITLEBAR_TOP_PAD))
            .pr(px(6.0))
            .child(
                titlebar_button(theme, Icon::More, true, "titlebar-main-menu", window, cx)
                    .when(open, |el| el.bg(theme.selected_bg()))
                    .when(!open, |el| el.tooltip(text_tooltip("Menu")))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.select_open = if this.select_open == Some(MAIN_MENU) {
                            None
                        } else {
                            Some(MAIN_MENU)
                        };
                        cx.notify();
                    })),
            )
            .children(menu)
            .into_any_element()
    }

    /// NAV-04: playback detection on/off (`recognition.detection_enabled`).
    pub(crate) fn toggle_detection(&mut self, cx: &mut gpui::Context<Self>) {
        self.state.update(cx, |s, cx| {
            let on = !s.settings.recognition.detection_enabled;
            s.settings.recognition.detection_enabled = on;
            s.save_settings();
            s.flash(
                if on {
                    "Playback detection is on."
                } else {
                    "Playback detection is off."
                },
                false,
            );
            cx.notify();
        });
    }

    /// NAV-04: pause or resume sending queued updates (SET-ACC-02 `account.sync_enabled`).
    pub(crate) fn toggle_auto_sync(&mut self, cx: &mut gpui::Context<Self>) {
        self.state.update(cx, |s, cx| {
            let on = !s.settings.account.sync_enabled;
            s.settings.account.sync_enabled = on;
            // Hands the config to the engine, which wakes and drains the queue when on.
            s.save_settings();
            s.flash(
                if on {
                    "Updates are sent to AniList again."
                } else {
                    "Updates stay in the queue until sending is turned back on."
                },
                false,
            );
            cx.notify();
        });
    }

    /// The About dialog from the main menu (NAV-04, UI-15).
    pub(crate) fn render_about(
        &mut self,
        window: &Window,
        cx: &mut gpui::Context<Self>,
    ) -> Option<AnyElement> {
        use seiton_ui::button::{btn_ghost, btn_primary};
        use seiton_ui::dialog::{dialog_body, dialog_card, dialog_title};
        let open = self.about_open.then_some(());
        let (shown, moving) = self.about_fx.sync(open.as_ref(), cx.reduce_motion());
        if moving {
            window.request_animation_frame();
        }
        let ((), phase) = shown?;
        let theme = Theme::of(cx).clone();
        let card = dialog_card(&theme)
            .id("about-card")
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.about_open = false;
                cx.notify();
            }))
            .child(dialog_title(
                &theme,
                format!("Seiton {}", env!("CARGO_PKG_VERSION")),
            ))
            .child(dialog_body(
                &theme,
                "A lightweight, offline-first anime tracker for AniList. Features follow Taiga, \
                 matching is ported from Seanime and the look comes from Zeron. \
                 Licensed under GPL-3.0-or-later.",
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        btn_ghost(&theme, "Source code")
                            .id("about-dlg-source")
                            .on_click(|_, _, cx| cx.open_url(SOURCE_URL)),
                    )
                    .child(
                        btn_ghost(&theme, "More...")
                            .id("about-dlg-more")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.about_open = false;
                                this.open_settings_at(
                                    crate::pages::settings::SettingsPage::About,
                                    cx,
                                );
                            })),
                    )
                    .child(btn_primary(&theme, "Close").id("about-dlg-close").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.about_open = false;
                            cx.notify();
                        }),
                    )),
            );
        Some(seiton_ui::dialog::modal_phase(
            "about",
            window.viewport_size(),
            div().child(card),
            phase,
        ))
    }

    /// Handlers for the menu commands that have shortcuts (NAV-07 F1).
    pub(crate) fn with_menu_actions(
        el: gpui::Stateful<gpui::Div>,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        el.on_action(cx.listener(|_, _: &crate::actions::OpenHelp, _, cx| {
            cx.open_url(HELP_URL);
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use WindowButton::{Close, Maximize, Minimize};

    fn layout(
        left: [Option<WindowButton>; 3],
        right: [Option<WindowButton>; 3],
    ) -> Option<WindowButtonLayout> {
        Some(WindowButtonLayout { left, right })
    }

    #[test]
    fn no_desktop_layout_keeps_the_classic_right_side() {
        assert_eq!(
            caption_sides(None, true, true),
            (vec![], vec![Minimize, Maximize, Close])
        );
    }

    #[test]
    fn gnome_layouts_place_and_order_the_buttons() {
        // "appmenu:minimize,maximize,close"
        let right = layout([None; 3], [Some(Minimize), Some(Maximize), Some(Close)]);
        assert_eq!(
            caption_sides(right, true, true),
            (vec![], vec![Minimize, Maximize, Close])
        );
        // "close,minimize,maximize:" (elementary / macOS style)
        let left = layout([Some(Close), Some(Minimize), Some(Maximize)], [None; 3]);
        assert_eq!(
            caption_sides(left, true, true),
            (vec![Close, Minimize, Maximize], vec![])
        );
        // GNOME's default "appmenu:close"
        let close_only = layout([None; 3], [Some(Close), None, None]);
        assert_eq!(caption_sides(close_only, true, true), (vec![], vec![Close]));
        // A layout with no buttons at all (set directly, not via the parser).
        assert_eq!(
            caption_sides(layout([None; 3], [None; 3]), true, true),
            (vec![], vec![])
        );
    }

    #[test]
    fn unsupported_controls_are_dropped() {
        let full = layout(
            [Some(Close), None, None],
            [Some(Minimize), Some(Maximize), None],
        );
        assert_eq!(
            caption_sides(full, false, true),
            (vec![Close], vec![Maximize])
        );
        assert_eq!(caption_sides(None, false, false), (vec![], vec![Close]));
    }

    /// gpui's parser (used for the portal value) on the strings from the issue.
    #[cfg(target_os = "linux")]
    #[test]
    fn gnome_strings_parse_as_expected() {
        // No valid buttons: gpui rejects the string, so the caller uses the default layout
        // and the caption buttons still show. Pinned here so the "no buttons" claim stays honest.
        assert!(WindowButtonLayout::parse("appmenu:").is_err());
        let parse = |s| WindowButtonLayout::parse(s).ok();
        assert_eq!(
            caption_sides(parse("appmenu:minimize,maximize,close"), true, true),
            (vec![], vec![Minimize, Maximize, Close])
        );
        assert_eq!(
            caption_sides(parse("close,minimize,maximize:"), true, true),
            (vec![Close, Minimize, Maximize], vec![])
        );
        assert_eq!(
            caption_sides(parse("close:maximize"), true, true),
            (vec![Close], vec![Maximize])
        );
    }
}
