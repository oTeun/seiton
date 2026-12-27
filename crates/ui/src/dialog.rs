//! Modal dialogs and tooltips.

use crate::typography::{Typography, ui_size};
use gpui::{
    AnyElement, AnyView, App, AppContext as _, Context, Div, ElementId, Empty,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Pixels,
    Render, SharedString, Size, Styled as _, Window, anchored, deferred, div, point, px,
};

use gpui::prelude::FluentBuilder as _;

use crate::focus;
use crate::frost::frosted;
use crate::motion::{Phase, dialog_overlay};
use crate::theme::{Theme, layout, scrim};

/// Dialog card: 360 wide, padding 20, radius 16.
pub fn dialog_card(theme: &Theme) -> Div {
    div()
        .w(px(360.0))
        .p(px(20.0))
        .rounded(px(layout::DIALOG_RADIUS))
        .bg(theme.float_bg())
        .shadow(theme.float_shadow())
        .border_1()
        .border_color(theme.float_border())
        .flex()
        .flex_col()
        .gap(px(12.0))
        .text_color(theme.text)
}

/// Dialog title: 15 px semibold.
pub fn dialog_title(theme: &Theme, title: impl Into<SharedString>) -> Div {
    div()
        .text_size(ui_size(layout::TEXT_TITLE))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text)
        .child(title.into())
}

/// Dialog body copy: 13 px muted.
pub fn dialog_body(theme: &Theme, copy: impl Into<SharedString>) -> Div {
    div()
        .text_size(ui_size(layout::TEXT_BODY))
        .line_height(ui_size(19.0))
        .text_color(theme.text_muted)
        .child(copy.into())
}

/// Full-window modal: scrim (swallows clicks and scrolls) plus the centred,
/// frosted `card` with the dialog entrance. `viewport` is the window size (an
/// anchored layer sizes to its children). Dismiss handling is the caller's:
/// wrap the card in its own `.on_mouse_down_out`/key handlers.
///
/// The card is a keyboard dialog scope (issue #14): when it opens, focus moves to its
/// first control (unless the caller already focused one of its fields), Tab and
/// Shift+Tab stay inside, and focus returns to the opener when it closes.
pub fn modal(id: impl Into<ElementId>, viewport: Size<Pixels>, card: Div) -> AnyElement {
    modal_inner(id.into(), viewport, card, None, Phase::Open)
}

/// [`modal`] through its life (MOTION.md 4.3): while `phase` is closing the scrim fades and
/// the card drops 4 px as it fades.
pub fn modal_phase(
    id: impl Into<ElementId>,
    viewport: Size<Pixels>,
    card: Div,
    phase: Phase,
) -> AnyElement {
    modal_inner(id.into(), viewport, card, None, phase)
}

/// A modal that closes when the scrim around the card is clicked (issue #50). Esc is
/// handled by the shell's `ClearSearch` action, which owns the open dialogs.
pub fn modal_dismissable(
    id: impl Into<ElementId>,
    viewport: Size<Pixels>,
    card: Div,
    on_dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    modal_inner(
        id.into(),
        viewport,
        card,
        Some(Box::new(on_dismiss)),
        Phase::Open,
    )
}

type DismissFn = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

fn modal_inner(
    id: ElementId,
    viewport: Size<Pixels>,
    card: Div,
    on_dismiss: Option<DismissFn>,
    phase: Phase,
) -> AnyElement {
    let shown = match phase {
        Phase::Open => 1.0,
        Phase::Closing(t) => 1.0 - t,
    };
    let dismissable = on_dismiss.is_some();
    let card = frosted(layout::DIALOG_RADIUS, card);
    // A press inside the card must not reach the scrim's dismiss handler.
    let card = div()
        .key_context(focus::DIALOG)
        .child(focus::scope_marker(focus::DIALOG))
        .when(dismissable, |el| {
            el.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        })
        .child(card);
    deferred(
        anchored().position(point(px(0.0), px(0.0))).child(
            div()
                .occlude()
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .when_some(on_dismiss, |el, f| {
                    el.on_mouse_down(MouseButton::Left, move |ev, window, cx| f(ev, window, cx))
                })
                .w(viewport.width)
                .h(viewport.height)
                .bg(scrim(0.60).opacity(shown))
                .flex()
                .items_center()
                .justify_center()
                .child(dialog_overlay(id, card, phase)),
        ),
    )
    .priority(2)
    .into_any_element()
}

/// The part of a mouse pointer below its tip, with some room.
const POINTER_H: f32 = 20.0;

/// A one-line frosted hover note. Hidden while a menu is open, which it would cover, unless it
/// belongs to a control `in_menu`.
pub struct TextTooltip {
    text: SharedString,
    in_menu: bool,
}

impl Render for TextTooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.in_menu && focus::menu_open(cx) {
            return Empty.into_any_element();
        }
        let theme = Theme::of(cx);
        let card = div()
            .max_w(px(320.0))
            .px(px(9.0))
            .py(px(6.0))
            .rounded(px(layout::CONTROL_RADIUS))
            .border_1()
            .border_color(theme.float_border())
            .bg(theme.float_bg())
            .shadow(theme.float_shadow())
            // Tooltips are drawn outside the root view, which sets the font.
            .font_family(Typography::of(cx).family)
            .text_size(ui_size(layout::TEXT_TINY))
            .text_color(theme.text_muted)
            .child(self.text.clone());
        // gpui puts the corner at the mouse, under the pointer and over what it explains.
        div()
            .pt(px(POINTER_H))
            .child(frosted(layout::CONTROL_RADIUS, card))
            .into_any_element()
    }
}

/// Builder for gpui's `.tooltip(..)`: `el.tooltip(text_tooltip("Sync now"))`.
pub fn text_tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    tooltip(text.into(), false)
}

/// [`text_tooltip`] for a control inside a menu or popover card.
pub fn menu_tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    tooltip(text.into(), true)
}

fn tooltip(
    text: SharedString,
    in_menu: bool,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |_, cx| {
        cx.new(|_| TextTooltip {
            text: text.clone(),
            in_menu,
        })
        .into()
    }
}
