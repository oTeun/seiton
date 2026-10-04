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
        let on_search = state.page() == crate::nav::Page::Search;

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
            // NAV-05: the global search box (filters the list, Enter searches AniList). On the
            // Search page it is wider and says which key searches where (SRCH-05).
            .child(
                div()
                    .id("titlebar-search")
                    .occlude()
                    .ml(px(12.0))
                    .w(px(if on_search { 480.0 } else { 320.0 }))
                    .child(
                        seiton_ui::input::search_field(&theme, &self.search)
                            .child(self.search_clear_button(&theme, cx))
                            .when(on_search, |el| {
                                el.child(crate::searchbox::search_key_hints(&theme))
                            }),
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
                    // NAV-04: the main menu.
                    .child(self.render_main_menu(&theme, cx))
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
    fn render_main_menu(&mut self, theme: &Theme, cx: &mut gpui::Context<Self>) -> AnyElement {
        use gpui::SharedString;
        use seiton_ui::menu::{float, menu_row, menu_separator, popover_card};
        use seiton_ui::toggle::toggle_switch;
        use seiton_ui::typography::ui_size;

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
                float("main-menu-in", card, 30.0, Shell::dismiss_select(cx))
            });
        div()
            .relative()
            .pt(px(layout::TITLEBAR_TOP_PAD))
            .pr(px(6.0))
            .child(
                icon_button(theme, Icon::More, true)
                    .id("titlebar-main-menu")
                    .occlude()
                    .when(open, |el| el.bg(theme.selected_bg()))
                    .tooltip(text_tooltip("Menu"))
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
        use seiton_ui::dialog::{dialog_body, dialog_card, dialog_title, modal};
        if !self.about_open {
            return None;
        }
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
        Some(modal("about", window.viewport_size(), div().child(card)))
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
