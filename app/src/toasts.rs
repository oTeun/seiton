//! The toast stack (UX.md 4.2): results of what the user just did, with Undo for list edits,
//! in the bottom-right corner above the status strip. Newest at the bottom, at most three.
//! A toast arrives with a short rise, holds while the pointer is over it, and fades out.

use gpui::{
    AnyElement, Context, ElementId, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, anchored, deferred, div, point,
    prelude::FluentBuilder as _, px,
};
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::frost::frosted;
use seiton_ui::icons::Icon;
use seiton_ui::notice::toast_card;
use seiton_ui::theme::{Theme, layout};

use crate::shell::Shell;
use crate::state::{TOAST_EXIT_SECS, ToastActionKind};

/// Gap between the stack and the window edge / status strip.
const MARGIN: f32 = 12.0;
const WIDTH: f32 = 360.0;
/// Bottom offset on `Page::Player` so toasts stay clear of the seek bar and bottom controls.
const PLAYER_BOTTOM_OFFSET: f32 = 98.0;

impl Shell {
    pub(crate) fn render_toasts(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.state.read(cx);
        if state.toasts.is_empty() {
            return None;
        }
        let theme = Theme::of(cx).clone();
        let reduced = cx.reduce_motion();
        let viewport = window.viewport_size();
        let mut stack = div()
            .flex()
            .flex_col()
            .items_end()
            .gap(px(layout::SPACE_SM));
        for t in state.toasts.iter() {
            let id = t.id;
            let leaving = (-t.left() / TOAST_EXIT_SECS).clamp(0.0, 1.0);
            let opacity = if reduced && leaving > 0.0 {
                0.0
            } else {
                1.0 - leaving
            };
            let card = toast_card(&theme, t.error, t.text.clone())
                .when_some(t.undo.as_ref(), |el, _| {
                    el.child(
                        btn_ghost(&theme, "Undo")
                            .id(ElementId::NamedInteger("toast-undo".into(), id))
                            .py(px(3.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.undo(id, cx));
                            })),
                    )
                })
                .when_some(t.action.clone(), |el, action| {
                    el.child(
                        btn_ghost(&theme, action.label)
                            .id(ElementId::NamedInteger("toast-action".into(), id))
                            .py(px(3.0))
                            .on_click(cx.listener(move |this, _, _, cx| match &action.kind {
                                ToastActionKind::Open(path) => cx.open_with_system(path),
                                ToastActionKind::SetupHelper(tool) => {
                                    this.state.update(cx, |s, _| s.dismiss_toast(id));
                                    this.open_setup_helper(*tool, cx);
                                }
                            })),
                    )
                })
                .child(
                    icon_button(&theme, Icon::Close, true)
                        .id(ElementId::NamedInteger("toast-close".into(), id))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.update(cx, |s, cx| {
                                s.dismiss_toast(id);
                                cx.notify();
                            });
                        })),
                );
            let toast = div()
                .id(ElementId::NamedInteger("toast".into(), id))
                .occlude()
                .opacity(opacity)
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.state.update(cx, |s, cx| {
                        s.toast_hovered = if *hovered { Some(id) } else { None };
                        cx.notify();
                    });
                }))
                .child(frosted(layout::CARD_RADIUS, card));
            stack = stack.child(seiton_ui::motion::arrive(
                ElementId::NamedInteger("toast-in".into(), id),
                toast,
            ));
        }
        let on_player = state.page() == crate::nav::Page::NowPlaying && state.builtin.theater;
        let x = if on_player {
            px(MARGIN + 8.0)
        } else {
            viewport.width - px(WIDTH + MARGIN + 8.0)
        };
        let bottom = viewport.height
            - px(if on_player {
                PLAYER_BOTTOM_OFFSET
            } else {
                layout::STATUS_STRIP_HEIGHT + MARGIN
            });
        Some(
            deferred(
                anchored()
                    .anchor(gpui::Anchor::BottomLeft)
                    .position(point(x, bottom))
                    .child(div().w(px(WIDTH)).child(stack)),
            )
            .priority(4)
            .into_any_element(),
        )
    }
}
