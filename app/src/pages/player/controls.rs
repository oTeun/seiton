//! Top bar, chapter-marked seek bar, volume slider and bottom control row (#408).

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, WindowControlArea, black, div,
    linear_color_stop, linear_gradient, prelude::FluentBuilder as _, px, relative, white,
};
use seiton_player::Chapter;
use seiton_ui::cut_text::cut_text;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::focus;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::{tabular, ui_size};

use super::{PlayerPage, SEEK_STEP, SeekHover, chapter_at, format_clock};
use crate::pages::slider::{drag_tracker, fraction};

const SEEK_ROW_H: f32 = 24.0;
const SEEK_TRACK_H: f32 = 4.0;
const SEEK_TRACK_ACTIVE_H: f32 = 6.0;
const SEEK_KNOB: f32 = 14.0;
const WATCHED_MARK: f32 = 16.0;
const VOL_TRACK_W: f32 = 84.0;
const VOL_TRACK_H: f32 = 4.0;
const CTRL_BTN: f32 = 34.0;
const CTRL_ICON: f32 = 18.0;
const PREVIEW_HALF_W: f32 = 44.0;

impl PlayerPage {
    /// Auto-hiding top bar over a subtle dark gradient: back button, episode title, window controls.
    pub(super) fn render_top_bar(
        &mut self,
        theme: &Theme,
        fullscreen: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (title, ep_meta) = self.episode_heading(cx);
        let fg = white();
        let fg_muted = white().opacity(0.72);
        let hover_bg = white().opacity(0.14);

        let left = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_MD))
            .min_w_0()
            .flex_1()
            .child(
                focus::control(div().id("player-back"), theme)
                    .size(px(CTRL_BTN))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(layout::CONTROL_RADIUS))
                    .text_color(fg)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(text_tooltip("Episodes"))
                    .child(icon(Icon::ArrowLeft).size(px(CTRL_ICON)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.dock_to_carousel(window, cx);
                    })),
            )
            .child(
                div()
                    .id("player-top-title")
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_baseline()
                    .gap(px(layout::SPACE_SM))
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.85))
                    .tooltip(text_tooltip("Episodes"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.dock_to_carousel(window, cx);
                    }))
                    .child(
                        div()
                            .truncate()
                            .text_size(ui_size(layout::TEXT_TITLE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg)
                            .child(cut_text(title)),
                    )
                    .when(!ep_meta.is_empty(), |el| {
                        el.child(
                            div()
                                .flex_none()
                                .truncate()
                                .text_size(ui_size(layout::TEXT_BODY))
                                .text_color(fg_muted)
                                .child(cut_text(ep_meta)),
                        )
                    }),
            );

        let captions = (!fullscreen).then(|| self.render_window_buttons(theme, window, cx));

        div()
            .id("player-top-bar")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .pt(px(layout::SPACE_MD))
            .pb(px(layout::SPACE_2XL))
            .px(px(layout::SPACE_LG))
            .bg(linear_gradient(
                180.0,
                linear_color_stop(black().opacity(0.78), 0.0),
                linear_color_stop(black().opacity(0.0), 1.0),
            ))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(layout::SPACE_MD))
            .when(!fullscreen, |el| {
                el.window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.titlebar_drag = true),
                    )
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, _| {
                        if this.titlebar_drag && ev.pressed_button == Some(MouseButton::Left) {
                            this.titlebar_drag = false;
                            window.start_window_move();
                        }
                    }))
            })
            .on_hover(cx.listener(|this, hovered, _, cx| {
                this.controls_hovered = *hovered;
                cx.notify();
            }))
            .child(left)
            .children(captions)
            .into_any_element()
    }

    fn episode_heading(&mut self, cx: &mut Context<Self>) -> (SharedString, SharedString) {
        let rec = {
            let s = self.state.read(cx);
            match &s.now.recognized {
                Some(r) => r.clone(),
                None => {
                    let fallback = s
                        .now
                        .unrecognized
                        .clone()
                        .unwrap_or_else(|| SharedString::from("Player"));
                    return (fallback, SharedString::default());
                }
            }
        };
        self.ensure_mapping(rec.anime_id, cx);
        let ep_title = (rec.number > 0)
            .then(|| {
                self.mapping
                    .as_ref()
                    .filter(|(id, _)| *id == rec.anime_id)
                    .and_then(|(_, m)| m.as_deref())
                    .and_then(|m| m.episode(rec.number))
                    .and_then(|e| {
                        e.title
                            .get("en")
                            .or_else(|| e.title.get("x-jat"))
                            .or_else(|| e.title.values().next())
                            .cloned()
                    })
                    .filter(|t| !t.trim().is_empty())
            })
            .flatten();
        let meta = match (rec.number > 0, ep_title) {
            (true, Some(name)) => format!("Episode {} · {name}", rec.number).into(),
            (true, None) => format!("Episode {}", rec.number).into(),
            (false, _) => SharedString::default(),
        };
        (rec.title, meta)
    }

    fn render_window_buttons(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fg = white().opacity(0.85);
        let hover_bg = white().opacity(0.14);
        let danger = theme.danger;
        let max_icon = if window.is_maximized() {
            Icon::WindowRestore
        } else {
            Icon::WindowMaximize
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_XS))
            .child(
                div()
                    .id("player-win-min")
                    .size(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(layout::CONTROL_RADIUS))
                    .text_color(fg)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .child(icon(Icon::WindowMinimize).size(px(14.0)))
                    .on_click(|_, window, cx| {
                        cx.stop_propagation();
                        window.minimize_window();
                    }),
            )
            .child(
                div()
                    .id("player-win-max")
                    .size(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(layout::CONTROL_RADIUS))
                    .text_color(fg)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .child(icon(max_icon).size(px(14.0)))
                    .on_click(|_, window, cx| {
                        cx.stop_propagation();
                        window.zoom_window();
                    }),
            )
            .child(
                div()
                    .id("player-win-close")
                    .size(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(layout::CONTROL_RADIUS))
                    .text_color(fg)
                    .cursor_pointer()
                    .hover(move |s| s.bg(danger).text_color(white()))
                    .child(icon(Icon::Close).size(px(14.0)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.stop_and_return(window, cx);
                    })),
            )
            .into_any_element()
    }

    /// Auto-hiding bottom bar over a dark gradient: chapter-marked seek bar + one control row.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_bottom_bar(
        &mut self,
        theme: &Theme,
        paused: bool,
        position: f64,
        duration: f64,
        volume: f64,
        muted: bool,
        chapters: &[Chapter],
        stream_segments: &[(f32, f32)],
        fullscreen: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shown = self.seek_drag.as_ref().map_or(position, |d| d.secs);
        let mark_pct = {
            let s = self.state.read(cx);
            match s.now.phase() {
                seiton_player::Phase::Watching { percent } => Some(percent),
                _ => None,
            }
        };

        let seek = self.render_seek_bar(
            theme,
            shown,
            duration,
            chapters,
            stream_segments,
            mark_pct,
            cx,
        );
        let row = self.render_control_row(
            theme, paused, shown, duration, volume, muted, fullscreen, cx,
        );

        div()
            .id("player-bottom-bar")
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .pt(px(layout::SPACE_2XL))
            .pb(px(layout::SPACE_LG))
            .px(px(layout::SPACE_XL))
            .bg(linear_gradient(
                0.0,
                linear_color_stop(black().opacity(0.84), 0.0),
                linear_color_stop(black().opacity(0.0), 1.0),
            ))
            .flex()
            .flex_col()
            .gap(px(layout::SPACE_XS))
            .on_hover(cx.listener(|this, hovered, _, cx| {
                this.controls_hovered = *hovered;
                if !hovered {
                    this.seek_hover = None;
                }
                cx.notify();
            }))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(seek)
            .child(row)
            .into_any_element()
    }

    /// Interactive seek bar with downloaded piece segments (#412), chapter ticks, 85% watched
    /// marker and hover/drag time preview.
    #[allow(clippy::too_many_arguments)]
    fn render_seek_bar(
        &self,
        theme: &Theme,
        at: f64,
        duration: f64,
        chapters: &[Chapter],
        stream_segments: &[(f32, f32)],
        mark_pct: Option<u8>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = self.seek_drag.is_some() || self.seek_hover.is_some();
        let ratio = if duration > 0.0 {
            (at / duration).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let track_h = if active {
            SEEK_TRACK_ACTIVE_H
        } else {
            SEEK_TRACK_H
        };
        let accent = theme.accent;

        // Chapter notches along the track (#408).
        let chapter_marks: Vec<AnyElement> = if duration > 0.0 {
            chapters
                .iter()
                .filter(|c| c.time > 0.5 && c.time < duration - 0.5)
                .map(|c| {
                    let frac = (c.time / duration).clamp(0.0, 1.0) as f32;
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(relative(frac))
                        .w(px(2.0))
                        .bg(black().opacity(0.75))
                        .into_any_element()
                })
                .collect()
        } else {
            Vec::new()
        };

        // Circular watched-threshold badge matching Now Playing's seek bar design (#408, NP-09).
        let threshold_tick = mark_pct.map(|pct| {
            div()
                .id("player-watched-mark")
                .absolute()
                .top(px((SEEK_ROW_H - WATCHED_MARK) * 0.5))
                .left(relative(f32::from(pct) / 100.0))
                .ml(px(-WATCHED_MARK * 0.5))
                .size(px(WATCHED_MARK))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(accent)
                .bg(black().opacity(0.85))
                .text_color(accent)
                .child(icon(Icon::Check).size(px(10.0)))
                .tooltip(text_tooltip(format!("Watched at {pct}%")))
        });

        // Floating timestamp + chapter preview while scrubbing or hovering.
        let preview = self
            .seek_drag
            .as_ref()
            .map(|d| {
                let r = if d.duration > 0.0 {
                    (d.secs / d.duration).clamp(0.0, 1.0) as f32
                } else {
                    0.0
                };
                (r, d.secs)
            })
            .or_else(|| self.seek_hover.as_ref().map(|h| (h.ratio, h.secs)))
            .filter(|_| duration > 0.0)
            .map(|(r, secs)| {
                let time = format_clock(secs);
                let label = match chapter_at(chapters, secs) {
                    Some(ch) => format!("{time} · {ch}"),
                    None => time,
                };
                let clamped = r.clamp(0.05, 0.95);
                div()
                    .absolute()
                    .bottom(px(SEEK_ROW_H + layout::SPACE_XS))
                    .left(relative(clamped))
                    .ml(px(-PREVIEW_HALF_W))
                    .px(px(layout::SPACE_SM))
                    .py(px(layout::SPACE_XS))
                    .rounded(px(layout::RADIUS_SM))
                    .bg(black().opacity(0.85))
                    .border_1()
                    .border_color(white().opacity(0.14))
                    .whitespace_nowrap()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(white())
                    .font_features(tabular())
                    .child(label)
            });

        let buffered_bands: Vec<AnyElement> = stream_segments
            .iter()
            .filter(|(s, e)| e > s)
            .map(|&(s, e)| {
                let s = s.clamp(0.0, 1.0);
                let w = (e.clamp(0.0, 1.0) - s).max(0.0);
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(s))
                    .w(relative(w))
                    .rounded_full()
                    .bg(white().opacity(0.32))
                    .into_any_element()
            })
            .collect();

        div()
            .id("player-seek")
            .relative()
            .w_full()
            .h(px(SEEK_ROW_H))
            .flex()
            .items_center()
            .cursor_pointer()
            .child(drag_tracker(
                self.seek_slot.clone(),
                self.seek_drag.is_some(),
                cx.weak_entity(),
                PlayerPage::on_seek_drag,
            ))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(track_h))
                    .rounded_full()
                    .bg(white().opacity(0.24))
                    .children(buffered_bands)
                    .child(div().h_full().w(relative(ratio)).rounded_full().bg(accent))
                    .children(chapter_marks),
            )
            .children(threshold_tick)
            .when(active && duration > 0.0, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px((SEEK_ROW_H - SEEK_KNOB) * 0.5))
                        .left(relative(ratio))
                        .ml(px(-SEEK_KNOB * 0.5))
                        .size(px(SEEK_KNOB))
                        .rounded_full()
                        .bg(white())
                        .border_2()
                        .border_color(accent),
                )
            })
            .children(preview)
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if !hovered {
                    this.seek_hover = None;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if duration > 0.0 {
                        this.update_seek_from_point(ev.position, duration, false, cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if duration > 0.0
                    && let Some(bounds) = this.seek_slot.get()
                {
                    let frac = fraction(ev.position.x, bounds, 0.0);
                    this.seek_hover = Some(SeekHover {
                        ratio: frac,
                        secs: f64::from(frac) * duration,
                    });
                    cx.notify();
                }
            }))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_control_row(
        &self,
        theme: &Theme,
        paused: bool,
        position: f64,
        duration: f64,
        volume: f64,
        muted: bool,
        fullscreen: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let vol_ratio = if muted {
            0.0
        } else {
            (volume / 100.0).clamp(0.0, 1.0) as f32
        };
        let vol_icon = if muted || volume <= 0.5 {
            Icon::VolumeMuted
        } else {
            Icon::VolumeHigh
        };
        let play_icon = if paused {
            Icon::PlayFilled
        } else {
            Icon::PauseFilled
        };
        let fs_icon = if fullscreen {
            Icon::FullscreenExit
        } else {
            Icon::Fullscreen
        };
        let accent = theme.accent;

        let left = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_XS))
            .child(
                player_btn(theme, "player-play", play_icon, false)
                    .tooltip(text_tooltip(if paused {
                        "Play (Space)"
                    } else {
                        "Pause (Space)"
                    }))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.focus.focus(window, cx);
                        this.state.read(cx).builtin_toggle_pause();
                        this.bump_activity(cx);
                    })),
            )
            .child(
                player_btn(theme, "player-back-10", Icon::SeekBack, false)
                    .tooltip(text_tooltip("Back 10 s (←)"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.focus.focus(window, cx);
                        this.state.read(cx).builtin_seek_relative(-SEEK_STEP);
                        this.bump_activity(cx);
                    })),
            )
            .child(
                player_btn(theme, "player-fwd-10", Icon::SeekForward, false)
                    .tooltip(text_tooltip("Forward 10 s (→)"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.focus.focus(window, cx);
                        this.state.read(cx).builtin_seek_relative(SEEK_STEP);
                        this.bump_activity(cx);
                    })),
            )
            .child(
                div()
                    .ml(px(layout::SPACE_SM))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(layout::SPACE_XS))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .font_features(tabular())
                    .child(div().text_color(white()).child(format_clock(position)))
                    .child(div().text_color(white().opacity(0.45)).child("/"))
                    .child(
                        div()
                            .text_color(white().opacity(0.68))
                            .child(format_clock(duration)),
                    ),
            );

        let volume_slider = div()
            .id("player-volume-slider")
            .relative()
            .w(px(VOL_TRACK_W))
            .h(px(CTRL_BTN))
            .flex()
            .items_center()
            .cursor_pointer()
            .child(drag_tracker(
                self.vol_slot.clone(),
                self.vol_dragging,
                cx.weak_entity(),
                PlayerPage::on_vol_drag,
            ))
            .child(
                div()
                    .w_full()
                    .h(px(VOL_TRACK_H))
                    .rounded_full()
                    .bg(white().opacity(0.24))
                    .child(
                        div()
                            .h_full()
                            .w(relative(vol_ratio))
                            .rounded_full()
                            .bg(accent),
                    ),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.vol_dragging = true;
                    this.update_volume_from_point(ev.position, cx);
                }),
            );

        let right = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_XS))
            .child(
                player_btn(theme, "player-mute", vol_icon, false)
                    .tooltip(text_tooltip(if muted { "Unmute (M)" } else { "Mute (M)" }))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.focus.focus(window, cx);
                        this.state.update(cx, |s, cx| s.builtin_toggle_mute(cx));
                        this.bump_activity(cx);
                    })),
            )
            .child(volume_slider)
            .child(
                player_btn(theme, "player-tracks", Icon::Subtitles, self.tracks_open)
                    .tooltip(text_tooltip("Subtitles & audio"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.tracks_open = !this.tracks_open;
                        if !this.tracks_open {
                            this.focus.focus(window, cx);
                        }
                        this.bump_activity(cx);
                        cx.notify();
                    })),
            )
            .child(
                player_btn(theme, "player-fullscreen", fs_icon, false)
                    .tooltip(text_tooltip(if fullscreen {
                        "Exit full screen (F)"
                    } else {
                        "Full screen (F)"
                    }))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.focus.focus(window, cx);
                        window.toggle_fullscreen();
                        this.bump_activity(cx);
                        cx.notify();
                    })),
            );

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(layout::SPACE_MD))
            .child(left)
            .child(right)
    }
}

fn player_btn(theme: &Theme, id: &'static str, glyph: Icon, active: bool) -> gpui::Stateful<Div> {
    let hover_bg = white().opacity(0.14);
    let fg = if active { theme.accent } else { white() };
    let active_bg = white().opacity(0.16);
    focus::control(div().id(id), theme)
        .size(px(CTRL_BTN))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(layout::CONTROL_RADIUS))
        .text_color(fg)
        .when(active, |el| el.bg(active_bg))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .child(icon(glyph).size(px(CTRL_ICON)))
}
