//! Small top-right watched indicator pill inside the player (#410).
//!
//! Appears briefly when the episode counts as watched (default 85%) with an Undo action, or asks
//! when the existing NP-03 Confirm rule triggers (skip-ahead). Positioned top-right so it never
//! covers bottom subtitles and stays visible in full screen.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use seiton_player::Phase;
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use super::PlayerPage;

/// Top offset clearing the auto-hiding top bar without dropping into the centre of the frame.
const PILL_TOP: f32 = 58.0;

impl PlayerPage {
    pub(super) fn render_watched_pill(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let s = self.state.read(cx);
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
