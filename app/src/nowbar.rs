//! Now-playing bar (NP-01, NP-05): what mpv plays, the update session phase and its buttons.
//! Hidden while nothing is active.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use seiton_player::{DenyReason, Phase};
use seiton_ui::button::{btn_ghost, btn_primary, icon_button};
use seiton_ui::clip;
use seiton_ui::cut_text::cut_text;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;
use seiton_ui::video::video_view;

use crate::nav::Page;
use crate::shell::Shell;

/// 16:9 miniature video thumbnail dimensions in the Now Playing bar (#413).
const MINI_W: f32 = 76.0;
const MINI_H: f32 = 42.0;

impl Shell {
    pub(crate) fn render_now_playing(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.state.read(cx).page() == Page::NowPlaying {
            return None;
        }
        let theme = Theme::of(cx).clone();
        // NP-12: candidate picker for unrecognized media.
        let candidates =
            if self.pages.play.candidates_open && self.state.read(cx).now.unrecognized.is_some() {
                self.state.update(cx, |s, _| s.unrecognized_candidates(8))
            } else {
                Vec::new()
            };
        let state = self.state.read(cx);
        let now = &state.now;

        let builtin_active = state.builtin.active;
        let builtin_paused = now.paused;
        let builtin_frame = builtin_active
            .then(|| state.builtin.surface.frame())
            .flatten();
        let builtin_dims = state.builtin.surface.dims();
        let mini_controls = |theme: &Theme, cx: &mut Context<Self>| {
            let pause_glyph = if builtin_paused {
                Icon::PlayFilled
            } else {
                Icon::PauseFilled
            };
            let pause_tip = if builtin_paused { "Play" } else { "Pause" };
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout::SPACE_XS))
                .child(
                    icon_button(theme, pause_glyph, true)
                        .id("np-mini-pause")
                        .tooltip(text_tooltip(pause_tip))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.state.read(cx).builtin_toggle_pause();
                        })),
                )
                .child(
                    icon_button(theme, Icon::Fullscreen, true)
                        .id("np-mini-expand")
                        .tooltip(text_tooltip("Full player"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.state.update(cx, |s, cx| {
                                s.set_builtin_theater(true, cx);
                                s.navigate(Page::NowPlaying, cx);
                            });
                        })),
                )
                .child(
                    icon_button(theme, Icon::Close, true)
                        .id("np-mini-stop")
                        .tooltip(text_tooltip("Stop watching (Q)"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.state.update(cx, |s, cx| s.stop_builtin_player(cx));
                        })),
                )
        };

        if let Some(name) = now.unrecognized.clone() {
            let open = self.pages.play.candidates_open;
            let mini_thumb = builtin_active.then(|| {
                let r = clip::inner_radius(layout::PANEL_RADIUS, 4.0);
                div()
                    .relative()
                    .flex_none()
                    .w(px(MINI_W))
                    .h(px(MINI_H))
                    .rounded(px(r))
                    .bg(gpui::black())
                    .child(video_view(
                        builtin_frame.clone(),
                        builtin_dims,
                        r,
                        |_, _| {},
                    ))
                    .child(clip::layer(r).border_1().border_color(theme.border))
            });
            let unrecognized = bar(&theme)
                .id("np-bar-unrecognized")
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, cx| {
                        if s.builtin.active {
                            s.set_builtin_theater(true, cx);
                        }
                        s.navigate(Page::NowPlaying, cx);
                    });
                }))
                .map(|el| match mini_thumb {
                    Some(v) => el.child(v),
                    None => el.child(icon(Icon::Warning).size(px(18.0)).text_color(theme.warning)),
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(cut_text(format!("Not recognized: {name}"))),
                )
                .child(
                    btn_primary(&theme, if open { "Hide" } else { "Choose anime" })
                        .id("np-choose")
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.pages.play.candidates_open = !this.pages.play.candidates_open;
                            cx.notify();
                        })),
                )
                .child(
                    btn_ghost(&theme, "Search AniList")
                        .id("np-search-more")
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.pages.play.candidates_open = false;
                            this.search_for_unrecognized(window, cx);
                        })),
                )
                .when(builtin_active, |el| el.child(mini_controls(&theme, cx)));
            if !open {
                return Some(unrecognized.into_any_element());
            }
            let list = div()
                .mt(px(layout::SPACE_XS_SM))
                .flex_none()
                .rounded(px(layout::PANEL_RADIUS))
                .border_1()
                .border_color(theme.border)
                .bg(theme.panel())
                .overflow_hidden()
                .child(self.candidate_rows(&theme, "np-cand", candidates, cx));
            return Some(
                div()
                    .flex()
                    .flex_col()
                    .child(list)
                    .child(unrecognized)
                    .into_any_element(),
            );
        }

        let rec = now.recognized.clone()?;
        let phase = now.phase();
        let playing = now.playing().is_some();
        let can_undo = now.commit_undo.is_some();
        let anime = state.row(rec.anime_id).map(|r| r.anime.clone());
        let source = anime.and_then(|a| self.poster_of(&a, cx));
        let total = rec.total.map_or("?".to_string(), |t| t.to_string());
        let id = rec.anime_id;

        let (subtitle, problem): (SharedString, bool) = match phase {
            Phase::Committed => (
                if rec.number > 0 {
                    format!("Updated to episode {}", rec.number).into()
                } else {
                    "List updated".into()
                },
                false,
            ),
            Phase::Confirming { due: true } => {
                let mut parts: Vec<String> = Vec::new();
                if rec.number > 0 {
                    parts.push(format!("Episode {}/{total}", rec.number));
                }
                parts.push("Skips ahead \u{2014} update anyway?".into());
                (parts.join(" \u{b7} ").into(), true)
            }
            _ => {
                let status = match phase {
                    Phase::Idle | Phase::Watching { .. } | Phase::Confirming { .. } => "",
                    Phase::Cancelled => "Update cancelled",
                    Phase::Denied(r) => match r {
                        DenyReason::AlreadyWatched => "Already watched",
                        DenyReason::InvalidEpisode => "Not a numbered episode",
                        DenyReason::OutsideLibrary => "Outside library",
                        DenyReason::SkipsAhead => "Skips ahead",
                    },
                    Phase::Committed => unreachable!(),
                };
                let mut parts: Vec<String> = Vec::new();
                if playing {
                    parts.push("Watching".into());
                }
                if rec.number > 0 {
                    parts.push(format!("Episode {}/{total}", rec.number));
                }
                if !status.is_empty() {
                    parts.push(status.into());
                }
                (parts.join(" \u{b7} ").into(), false)
            }
        };

        let buttons = match phase {
            Phase::Committed if can_undo => Some(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .gap(px(layout::SPACE_XS_SM))
                    .child(
                        btn_ghost(&theme, "Undo")
                            .id("np-undo")
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.state.update(cx, |s, cx| s.undo_commit(cx));
                            })),
                    ),
            ),
            Phase::Confirming { due: true } => Some(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .gap(px(layout::SPACE_XS_SM))
                    .child(
                        btn_primary(&theme, format!("Update to {}", rec.number))
                            .id("np-confirm")
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.state.update(cx, |s, cx| s.accept_update(cx));
                            })),
                    )
                    .child(
                        btn_ghost(&theme, "Cancel")
                            .id("np-ignore")
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.state.update(cx, |s, cx| s.cancel_update(cx));
                            })),
                    ),
            ),
            _ => None,
        };

        let leading: AnyElement = if builtin_active && builtin_frame.is_some() {
            let r = clip::inner_radius(layout::PANEL_RADIUS, 4.0);
            div()
                .relative()
                .flex_none()
                .w(px(MINI_W))
                .h(px(MINI_H))
                .rounded(px(r))
                .bg(gpui::black())
                .child(video_view(builtin_frame, builtin_dims, r, |_, _| {}))
                .child(clip::layer(r).border_1().border_color(theme.border))
                .into_any_element()
        } else {
            poster(&theme, ("np-poster-img", id.0 as usize), source, 32.0).into_any_element()
        };

        Some(
            bar(&theme)
                .id("np-bar")
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, cx| {
                        if s.builtin.active {
                            s.set_builtin_theater(true, cx);
                        }
                        s.navigate(Page::NowPlaying, cx);
                    });
                }))
                .child(leading)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(layout::SPACE_2XS))
                        .child(
                            div()
                                .truncate()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .child(cut_text(rec.title.clone())),
                        )
                        .when(!subtitle.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_size(ui_size(layout::TEXT_SMALL))
                                    .text_color(if problem {
                                        theme.warning
                                    } else {
                                        theme.text_muted
                                    })
                                    .truncate()
                                    .child(cut_text(subtitle)),
                            )
                        }),
                )
                .children(buttons)
                .when(builtin_active, |el| el.child(mini_controls(&theme, cx)))
                .into_any_element(),
        )
    }
}

fn bar(theme: &Theme) -> gpui::Div {
    div()
        .mt(px(layout::SPACE_XS_SM))
        .h(px(52.0))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout::SPACE_MD))
        .px(px(layout::SPACE_MD))
        .rounded(px(layout::PANEL_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.panel())
        .text_size(ui_size(layout::TEXT_BODY))
}
