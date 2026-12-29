//! Unified theater overlay for [`NowPlayingPage`] (#408, #414).
//!
//! Morphs the live video seamlessly between Now Playing's center carousel card (`t = 0.0`) and
//! the full window (`t = 1.0`), reusing the exact same 720 px `np_bar` and `np_controls` column
//! so docked and theater playback are one surface.

use gpui::{
    AnyElement, BoxShadow, ClickEvent, Context, FontWeight, InteractiveElement as _,
    IntoElement as _, MouseButton, MouseMoveEvent, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, WindowControlArea, black, div,
    linear_color_stop, linear_gradient, point, prelude::FluentBuilder as _, px,
};
use seiton_ui::button::icon_button_sized;
use seiton_ui::clip;
use seiton_ui::cut_text::cut_text;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::episode::ART_RADIUS;
use seiton_ui::icons::Icon;
use seiton_ui::theme::{Theme, ThemePreset, grey, layout};
use seiton_ui::typography::ui_size;
use seiton_ui::video::video_view;

use super::watched::Bar;
use super::{COLUMN_W, NowPlayingPage, Playing, np_title};

/// Top bar height in theater mode.
const TOP_BAR_H: f32 = 52.0;
/// Bottom scrim height clearing the 720 px control column cleanly.
const BOTTOM_PAD_TOP: f32 = 44.0;
/// Dock chevron button size in the theater top bar.
const TOP_BTN: f32 = 34.0;
const TOP_BTN_ICON: f32 = 18.0;

impl NowPlayingPage {
    /// Render the morphing video and unified theater controls above the Shell chrome (`t` in
    /// `(0.0, 1.0]`). Always reuses `center_card_bounds` from the live Now Playing layout.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_theater_layer(
        &mut self,
        theater_t: f32,
        window_r: f32,
        caption_left: Option<AnyElement>,
        caption_right: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let app_theme = Theme::of(cx).clone();
        // Controls over dark video stay readable in light mode while keeping the user's accent.
        let overlay_theme = if app_theme.is_dark() {
            app_theme.clone()
        } else {
            Theme::new(
                ThemePreset::DEFAULT.background,
                app_theme.accent_pick,
                app_theme.surface_style,
            )
        };
        let p = self.playing(cx);
        self.forget_old_seeks(&p);
        let fullscreen = window.is_fullscreen();
        let vp = window.viewport_size();
        let card = self.center_card_bounds.get();
        let t = theater_t.clamp(0.0, 1.0);
        let target_r = if fullscreen { 0.0 } else { window_r };
        let has_card = f32::from(card.size.width) > 1.0 && f32::from(card.size.height) > 1.0;

        let lerp = |a: f32, b: f32| a + (b - a) * t;
        let (x, y, w, h, r) = if has_card {
            (
                lerp(f32::from(card.origin.x), 0.0),
                lerp(f32::from(card.origin.y), 0.0),
                lerp(f32::from(card.size.width), f32::from(vp.width)),
                lerp(f32::from(card.size.height), f32::from(vp.height)),
                lerp(ART_RADIUS, target_r),
            )
        } else {
            (
                0.0,
                0.0,
                f32::from(vp.width),
                f32::from(vp.height),
                target_r,
            )
        };

        let (vframe, vdims, resize_cb) = {
            let s = self.state.read(cx);
            (
                s.builtin.surface.frame(),
                s.builtin.surface.dims(),
                s.builtin.resize_callback(),
            )
        };
        let video = video_view(vframe, vdims, r, resize_cb);

        // Smoothly fade the card's border and drop shadow out as it expands into full-window.
        let card_chrome = (1.0 - t).clamp(0.0, 1.0);
        let video_box = div()
            .id("np-theater-video")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .rounded(px(r))
            .bg(black())
            .when(card_chrome > 0.01, |el| {
                el.shadow(vec![BoxShadow {
                    color: grey(0)
                        .opacity(if app_theme.is_dark() { 0.55 } else { 0.2 } * card_chrome),
                    offset: point(px(0.0), px(18.0 * card_chrome)),
                    blur_radius: px(50.0 * card_chrome),
                    spread_radius: px(0.0),
                    inset: false,
                }])
            })
            .child(video)
            .when(card_chrome > 0.01, |el| {
                el.child(
                    clip::layer(r)
                        .border_1()
                        .border_color(app_theme.border.opacity(card_chrome)),
                )
            })
            .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                this.bump_activity(cx);
                if this.tracks_open || this.score_open {
                    this.tracks_open = false;
                    this.score_open = false;
                    cx.notify();
                    return;
                }
                if ev.click_count() == 2 {
                    window.toggle_fullscreen();
                    cx.notify();
                } else {
                    this.state.read(cx).builtin_toggle_pause();
                }
            }));

        let controls_vis = self.controls_visible(p.paused || p.buffering);
        let chrome_alpha = if controls_vis { t } else { 0.0 };

        let (top_bar, bottom_bar) = if chrome_alpha > 0.01 {
            let top = self.theater_top_bar(
                &overlay_theme,
                &p,
                r,
                fullscreen,
                caption_left,
                caption_right,
                cx,
            );
            let bottom = self.theater_bottom_bar(&overlay_theme, &app_theme, &p, r, fullscreen, cx);
            (
                Some(top.opacity(chrome_alpha)),
                Some(bottom.opacity(chrome_alpha)),
            )
        } else {
            (None, None)
        };

        let root = div()
            .id("np-theater-layer")
            .absolute()
            .inset_0()
            .occlude()
            .child(clip::layer(target_r).bg(black().opacity(t)))
            .child(video_box)
            .children(top_bar)
            .children(bottom_bar)
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if !this.titlebar_drag {
                    let was_hidden = !this.controls_visible(this.state.read(cx).now.paused);
                    this.bump_activity(cx);
                    if was_hidden {
                        cx.notify();
                    }
                } else if ev.pressed_button == Some(MouseButton::Left) {
                    this.titlebar_drag = false;
                }
            }));

        self.with_player_actions(root, cx).into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn theater_top_bar(
        &mut self,
        theme: &Theme,
        p: &Playing,
        corner_r: f32,
        fullscreen: bool,
        caption_left: Option<AnyElement>,
        caption_right: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let (anime_title, ep_subtitle): (SharedString, Option<SharedString>) =
            if let Some(r) = p.recognized.clone() {
                let show = self.show(p, &r, cx);
                let ep_title = np_title(p, &show, r.number);
                let sub = match (r.number > 0, ep_title) {
                    (true, Some(t)) => Some(format!("Episode {} \u{b7} {t}", r.number).into()),
                    (true, None) => Some(format!("Episode {}", r.number).into()),
                    (false, Some(t)) => Some(t),
                    (false, None) => None,
                };
                (r.title, sub)
            } else {
                (p.name.clone().into(), None)
            };

        let dock = icon_button_sized(theme, Icon::ChevronDown, true, TOP_BTN, TOP_BTN_ICON)
            .id("np-theater-dock")
            .tooltip(text_tooltip("Episodes"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.tracks_open = false;
                this.score_open = false;
                this.state
                    .update(cx, |s, cx| s.set_builtin_theater(false, cx));
            }));

        div()
            .id("np-theater-top")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(TOP_BAR_H))
            .rounded_tl(px(corner_r))
            .rounded_tr(px(corner_r))
            .bg(linear_gradient(
                180.0,
                linear_color_stop(grey(0).opacity(0.72), 0.0),
                linear_color_stop(grey(0).opacity(0.0), 1.0),
            ))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px(px(layout::SPACE_MD))
            .gap(px(layout::SPACE_SM))
            .text_color(theme.text)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.controls_hovered = *hovered;
                cx.notify();
            }))
            .when(!fullscreen, |el| {
                el.window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.titlebar_drag = true),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.titlebar_drag = false),
                    )
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, _| {
                        if this.titlebar_drag && ev.pressed_button == Some(MouseButton::Left) {
                            this.titlebar_drag = false;
                            window.start_window_move();
                        }
                    }))
                    .on_click(|ev: &ClickEvent, window, _| {
                        if ev.click_count() == 2 {
                            window.zoom_window();
                        }
                    })
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(layout::SPACE_SM))
                    .children(caption_left)
                    .child(dock)
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_baseline()
                            .gap(px(layout::SPACE_SM))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(ui_size(layout::TEXT_TITLE))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child(cut_text(anime_title)),
                            )
                            .children(ep_subtitle.map(|sub| {
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(ui_size(layout::TEXT_BODY))
                                    .text_color(theme.text_muted)
                                    .child(cut_text(sub))
                            })),
                    ),
            )
            .children(caption_right)
    }

    fn theater_bottom_bar(
        &mut self,
        theme: &Theme,
        menu_theme: &Theme,
        p: &Playing,
        corner_r: f32,
        fullscreen: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let (bar, mark, list, score, buttons) = if let Some(r) = p.recognized.clone() {
            let show = self.show(p, &r, cx);
            let mid = self.episode(&show, p, r.number, cx);
            let bar = if p.buffering {
                self.buffering_bar(cx)
            } else {
                Bar::of(p.live, p.position, p.starts, mid.offer.download.as_ref())
            };
            let list = p.standing.button().map(|b| self.np_watched(theme, b, cx));
            let score = self.finale_score_button(theme, menu_theme, p, &show, cx);
            let buttons = self.np_buttons(theme, p, Some((&show, &mid)), None, cx);
            (bar, p.standing.marked_at(), list, score, buttons)
        } else {
            let bar = if p.buffering {
                self.buffering_bar(cx)
            } else {
                Bar::of(true, p.position, None, None)
            };
            let buttons = self.np_buttons(theme, p, None, None, cx);
            (bar, None, None, None, buttons)
        };

        div()
            .id("np-theater-bottom")
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .rounded_bl(px(corner_r))
            .rounded_br(px(corner_r))
            .pt(px(BOTTOM_PAD_TOP))
            .pb(px(layout::SPACE_XL))
            .bg(linear_gradient(
                0.0,
                linear_color_stop(grey(0).opacity(0.84), 0.0),
                linear_color_stop(grey(0).opacity(0.0), 1.0),
            ))
            .text_color(theme.text)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.controls_hovered = *hovered;
                cx.notify();
            }))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w_full()
                    .max_w(px(COLUMN_W + 2.0 * layout::SPACE_XL))
                    .mx_auto()
                    .px(px(layout::SPACE_XL))
                    .flex()
                    .flex_col()
                    .gap(px(layout::SPACE_LG))
                    .child(self.np_bar(theme, p, &bar, mark, cx))
                    .child(self.np_controls(
                        theme, menu_theme, p, list, score, buttons, true, fullscreen, cx,
                    )),
            )
    }
}
