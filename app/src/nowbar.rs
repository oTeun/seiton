//! Now-playing bar (NP-01, NP-05): what mpv plays, the update session phase and its buttons.
//! Hidden while nothing is recognized.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use seiton_player::{ConfirmReason, DenyReason, Phase};
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use crate::shell::Shell;

fn clock(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

impl Shell {
    pub(crate) fn render_now_playing(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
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

        if let Some(name) = now.unrecognized.clone() {
            let open = self.pages.play.candidates_open;
            let unrecognized = bar(&theme)
                .child(icon(Icon::Warning).size(px(18.0)).text_color(theme.warning))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().truncate().child(format!("Not recognized: {name}")))
                        .child(
                            div()
                                .text_size(ui_size(layout::TEXT_SMALL))
                                .text_color(theme.text_muted)
                                .child("Pick the anime, or right-click it in your list and choose \"This is what's playing\"."),
                        ),
                )
                .child(
                    btn_primary(&theme, if open { "Hide" } else { "Choose anime..." })
                        .id("np-choose")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pages.play.candidates_open = !this.pages.play.candidates_open;
                            cx.notify();
                        })),
                )
                .child(
                    btn_ghost(&theme, "Search for more")
                        .id("np-search-more")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.pages.play.candidates_open = false;
                            if let Some(q) = this.state.read(cx).unrecognized_query() {
                                this.search.update(cx, |i, cx| i.set_value(q, window, cx));
                                this.on_search_enter(false, cx);
                            }
                        })),
                );
            if !open {
                return Some(unrecognized.into_any_element());
            }
            let mut list = div()
                .mt(px(6.0))
                .flex()
                .flex_col()
                .rounded(px(layout::PANEL_RADIUS))
                .border_1()
                .border_color(theme.border)
                .bg(theme.bg)
                .py(px(4.0));
            if candidates.is_empty() {
                list = list.child(
                    div()
                        .px(px(12.0))
                        .py(px(6.0))
                        .text_color(theme.text_muted)
                        .child("No similar anime on your list. Try \"Search for more\"."),
                );
            }
            for (i, (id, title, score)) in candidates.into_iter().enumerate() {
                let score = if score.is_finite() {
                    format!("{score:.2}")
                } else {
                    "synonym".into()
                };
                list = list.child(
                    div()
                        .id(("np-cand", i))
                        .flex()
                        .flex_row()
                        .gap(px(12.0))
                        .px(px(12.0))
                        .py(px(5.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.element_hover))
                        .child(div().flex_1().truncate().child(title))
                        .child(
                            div()
                                .text_size(ui_size(layout::TEXT_SMALL))
                                .text_color(theme.text_muted)
                                .child(format!("score {score}")),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pages.play.candidates_open = false;
                            this.state.update(cx, |s, cx| s.set_now_playing(id, cx));
                        })),
                );
            }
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
        let anime = state.row(rec.anime_id).map(|r| r.anime.clone());
        let source = anime.and_then(|a| self.poster_of(&a, cx));
        let total = rec.total.map_or("?".to_string(), |t| t.to_string());
        let id = rec.anime_id;
        let changes_status = self.state.read(cx).update_changes_status(id, rec.number);
        let (status, problem): (SharedString, bool) = match phase {
            Phase::Idle => ("".into(), false),
            Phase::Countdown { remaining, paused } => (
                if paused {
                    format!("Paused · updating in {}", clock(remaining)).into()
                } else {
                    format!("Updating in {}", clock(remaining)).into()
                },
                false,
            ),
            Phase::WaitingForClose => ("Updates when mpv closes".into(), false),
            Phase::Confirming(ConfirmReason::SkipsAhead) => (
                format!(
                    "Episode {} skips ahead of your progress. Update anyway?",
                    rec.number
                )
                .into(),
                true,
            ),
            Phase::Confirming(ConfirmReason::Asked) => ("Update your list?".into(), false),
            Phase::Committed => ("List updated".into(), false),
            Phase::Cancelled => ("Update cancelled".into(), false),
            Phase::Denied(r) => (
                match r {
                    DenyReason::AlreadyWatched => "Already watched",
                    DenyReason::InvalidEpisode => "Not a list episode",
                    DenyReason::OutsideLibrary => "Outside your library folders",
                    DenyReason::SkipsAhead => "Skips ahead; ignored",
                }
                .into(),
                false,
            ),
        };

        let buttons = div()
            .flex()
            .flex_row()
            .gap(px(6.0))
            .when(
                matches!(phase, Phase::Countdown { .. } | Phase::WaitingForClose),
                |el| {
                    el.child(btn_primary(&theme, "Update now").id("np-update").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |s, cx| s.accept_update(cx))
                        }),
                    ))
                    .child(
                        btn_ghost(&theme, "Cancel")
                            .id("np-cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.cancel_update(cx))
                            })),
                    )
                },
            )
            // NP-10: keep the status, or stop asking.
            .when(
                matches!(phase, Phase::Confirming(ConfirmReason::Asked)) && changes_status,
                |el| {
                    el.child(
                        btn_ghost(&theme, "Keep status")
                            .id("np-keep")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state
                                    .update(cx, |s, cx| s.accept_update_keep_status(cx))
                            })),
                    )
                },
            )
            .when(
                matches!(phase, Phase::Confirming(ConfirmReason::Asked)),
                |el| {
                    el.child(
                        btn_ghost(&theme, "Update, don't ask again")
                            .id("np-dont-ask")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.accept_update_dont_ask(cx))
                            })),
                    )
                },
            )
            .when(matches!(phase, Phase::Confirming(_)), |el| {
                el.child(
                    btn_primary(&theme, format!("Update to {}", rec.number))
                        .id("np-confirm")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |s, cx| s.accept_update(cx))
                        })),
                )
                .child(btn_ghost(&theme, "Ignore").id("np-ignore").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |s, cx| s.cancel_update(cx))
                    }),
                ))
            })
            .when(matches!(phase, Phase::Cancelled), |el| {
                el.child(
                    btn_ghost(&theme, "Update")
                        .id("np-update-after-cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |s, cx| s.accept_update(cx))
                        })),
                )
            });

        Some(
            bar(&theme)
                .child(
                    div()
                        .id("np-poster")
                        .cursor_pointer()
                        .child(poster(
                            &theme,
                            ("np-poster-img", id.0 as usize),
                            source,
                            32.0,
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_details(id, cx))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .id("np-title")
                                .truncate()
                                .cursor_pointer()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .child(rec.title.clone())
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.open_details(id, cx)),
                                ),
                        )
                        .child(
                            div()
                                .text_size(ui_size(layout::TEXT_SMALL))
                                .text_color(if problem {
                                    theme.warning
                                } else {
                                    theme.text_muted
                                })
                                .truncate()
                                .child(format!(
                                    "Watching · Episode {}/{} · {status}",
                                    rec.number, total
                                )),
                        ),
                )
                .child(buttons)
                .into_any_element(),
        )
    }
}

fn bar(theme: &Theme) -> gpui::Div {
    div()
        .mt(px(6.0))
        .h(px(52.0))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .px(px(12.0))
        .rounded(px(layout::PANEL_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.bg)
        .text_size(ui_size(layout::TEXT_BODY))
}
