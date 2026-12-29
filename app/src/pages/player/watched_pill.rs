//! Small top-right watched indicator pill inside the player (#410).
//!
//! Appears briefly when the episode counts as watched (default 85%) with an Undo action, or asks
//! when the existing NP-03 Confirm rule triggers (skip-ahead). Positioned top-right so it never
//! covers bottom subtitles and stays visible in full screen.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, StyledImage as _, div, img,
    prelude::FluentBuilder as _, px,
};
use seiton_core::AnimeId;
use seiton_player::Phase;
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::cut_text::cut_text;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::loader::spinner;
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use super::PlayerPage;
use crate::stills::{EpisodeImage, anime_image, episode_image};

/// Top offset clearing the auto-hiding top bar without dropping into the centre of the frame.
const PILL_TOP: f32 = 58.0;

impl PlayerPage {
    /// Buffering state while streaming before the first video frame arrives (#412): shows the
    /// episode picture behind a frosted card with the release name, speed/peers and Change.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_buffering(
        &mut self,
        theme: &Theme,
        anime_id: AnimeId,
        episode: u32,
        release_name: String,
        speed_bps: u64,
        live_peers: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.ensure_mapping(anime_id, cx);
        let backdrop = {
            let still_url = self
                .mapping
                .as_ref()
                .filter(|(id, _)| *id == anime_id)
                .and_then(|(_, m)| m.as_deref())
                .and_then(|m| m.episode(episode))
                .and_then(|e| e.image.as_deref())
                .filter(|u| !u.is_empty());
            let anime = self.state.read(cx).anime(anime_id).cloned();
            episode_image(
                &self.state,
                EpisodeImage {
                    id: anime_id,
                    n: episode,
                    still_url,
                    has_file: false,
                    blur: true,
                    large: true,
                },
                cx,
            )
            .or_else(|| {
                anime
                    .as_ref()
                    .and_then(|a| anime_image(&self.state, a, true, cx))
            })
        };
        let rate = if speed_bps > 0 {
            format!("{} · {live_peers} peers", format_speed(speed_bps))
        } else if live_peers > 0 {
            format!("{live_peers} peers")
        } else {
            "Connecting…".to_string()
        };
        div()
            .id("player-buffering")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .when_some(backdrop, |el, src| {
                el.child(
                    img(src)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .opacity(0.35),
                )
            })
            .child(
                div()
                    .id("player-buf-card")
                    .max_w(px(460.0))
                    .px(px(layout::SPACE_XL))
                    .py(px(layout::SPACE_LG))
                    .rounded(px(layout::CARD_RADIUS))
                    .border_1()
                    .border_color(theme.float_border())
                    .bg(theme.float_bg())
                    .shadow(theme.float_shadow())
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(layout::SPACE_SM))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(spinner("player-buf-spin", 22.0, theme.accent))
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .text_size(ui_size(layout::TEXT_BODY))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(cut_text(release_name)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(layout::SPACE_MD))
                            .child(
                                div()
                                    .text_size(ui_size(layout::TEXT_SMALL))
                                    .text_color(theme.text_muted)
                                    .child(rate),
                            )
                            .child(btn_ghost(theme, "Change").id("player-buf-change").on_click(
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.state
                                        .update(cx, |s, cx| s.stream_try_another_release(cx));
                                }),
                            )),
                    ),
            )
            .into_any_element()
    }

    /// Floating "Skip opening" / "Skip ending" button above the bottom-right controls (#416).
    pub(super) fn render_skip_button(
        &self,
        theme: &Theme,
        pos: f64,
        duration: f64,
        chapters: &[seiton_player::Chapter],
        controls_visible: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let seg = seiton_player::active_skip(chapters, pos, duration)?;
        let target = seg.end;
        let bottom = if controls_visible { 92.0 } else { 32.0 };
        Some(
            div()
                .id("player-skip-anchor")
                .absolute()
                .right(px(layout::SPACE_XL))
                .bottom(px(bottom))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    pill_shell(theme)
                        .id("player-skip-btn")
                        .pr(px(layout::SPACE_MD))
                        .cursor_pointer()
                        .hover(|s| s.border_color(theme.accent))
                        .child(
                            div()
                                .text_size(ui_size(layout::TEXT_BODY))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text)
                                .child(seg.kind.button_label()),
                        )
                        .child(icon(Icon::SkipNext).size(px(15.0)).text_color(theme.accent))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.focus.focus(window, cx);
                            this.state.read(cx).seek_to(target);
                            this.bump_activity(cx);
                        })),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_watched_pill(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let s = self.state.read(cx);
        // #401, #412: "Too slow to play" inside the player takes priority while stalled.
        if s.builtin
            .stream
            .as_ref()
            .is_some_and(|st| st.too_slow.is_some())
        {
            let pill = pill_shell(theme)
                .id("player-too-slow-pill")
                .child(icon(Icon::Warning).size(px(15.0)).text_color(theme.warning))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_BODY))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child("Too slow to play"),
                )
                .child(
                    btn_primary(theme, "Try another")
                        .id("player-slow-other")
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.state
                                .update(cx, |s, cx| s.stream_try_another_release(cx));
                        })),
                )
                .child(
                    btn_ghost(theme, "Notify when ready")
                        .id("player-slow-notify")
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.state
                                .update(cx, |s, cx| s.stream_notify_when_ready(cx));
                        })),
                );
            return Some(
                div()
                    .id("player-slow-anchor")
                    .absolute()
                    .top(px(PILL_TOP))
                    .right(px(layout::SPACE_XL))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(pill)
                    .into_any_element(),
            );
        }
        let rec = s.now.recognized.as_ref()?;
        let phase = s.now.phase();
        let can_undo = s.now.commit_undo.is_some();
        let ep = rec.number;

        let pill = match phase {
            Phase::Committed if can_undo && self.show_committed_pill() => {
                let label = if ep > 0 {
                    format!("Episode {ep} watched")
                } else {
                    "Marked watched".to_string()
                };
                pill_shell(theme)
                    .id("player-watched-pill")
                    .child(icon(Icon::Check).size(px(15.0)).text_color(theme.accent))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_BODY))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(label),
                    )
                    .child(btn_ghost(theme, "Undo").id("player-watched-undo").on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.state.update(cx, |s, cx| s.undo_commit(cx));
                        }),
                    ))
            }
            Phase::Confirming { due: true } => {
                let label = if ep > 0 {
                    format!("Mark Ep {ep} watched?")
                } else {
                    "Update list?".to_string()
                };
                pill_shell(theme)
                    .id("player-confirm-pill")
                    .child(icon(Icon::Warning).size(px(15.0)).text_color(theme.warning))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_BODY))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(label),
                    )
                    .child(
                        btn_primary(theme, "Update")
                            .id("player-confirm-yes")
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.state.update(cx, |s, cx| s.accept_update(cx));
                            })),
                    )
                    .child(btn_ghost(theme, "Cancel").id("player-confirm-no").on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.state.update(cx, |s, cx| s.cancel_update(cx));
                        }),
                    ))
            }
            _ => return None,
        };

        Some(
            div()
                .id("player-watched-anchor")
                .absolute()
                .top(px(PILL_TOP))
                .right(px(layout::SPACE_XL))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(pill)
                .into_any_element(),
        )
    }
}

fn pill_shell(theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout::SPACE_SM_MD))
        .pl(px(layout::SPACE_MD))
        .pr(px(layout::SPACE_SM))
        .py(px(layout::SPACE_XS_SM))
        .rounded(px(layout::CARD_RADIUS))
        .border_1()
        .border_color(theme.float_border())
        .bg(theme.float_bg())
        .shadow(theme.float_shadow())
}

fn format_speed(bps: u64) -> String {
    if bps >= 1024 * 1024 {
        format!("{:.1} MB/s", bps as f64 / (1024.0 * 1024.0))
    } else if bps >= 1024 {
        format!("{} KB/s", bps / 1024)
    } else {
        format!("{bps} B/s")
    }
}
