//! Shared widgets and formatting helpers for the Torrents pages and Settings > Torrents.

use gpui::{
    AnyElement, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_ui::cut_text::cut_text;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{popover_card, select_row, select_trigger};
use seiton_ui::theme::{Theme, hairline, layout};
use seiton_ui::typography::ui_size;

use super::TorrentsPage;

/// A 16 px checkbox.
pub(super) fn checkbox(theme: &Theme, checked: bool) -> Div {
    div()
        .size(px(16.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(layout::RADIUS_SM))
        .border_1()
        .cursor_pointer()
        .border_color(if checked {
            theme.accent_strong
        } else {
            hairline(0.25)
        })
        .when(checked, |el| el.bg(theme.accent_strong))
        .when(checked, |el| {
            el.child(icon(Icon::Check).size(px(12.0)).text_color(theme.on_accent))
        })
}

/// Small muted caption text.
pub(crate) fn caption(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.text_muted)
        .child(cut_text(text))
}

pub(super) fn new_input<V: 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
    v: &str,
) -> Entity<InputState> {
    use gpui::AppContext as _;
    let e = cx.new(|cx| InputState::new(window, cx));
    set_input(&e, v.to_string(), window, cx);
    e
}

pub(crate) fn read_input(e: &Entity<InputState>, cx: &gpui::App) -> String {
    e.read(cx).value().trim().to_string()
}

pub(crate) fn set_input<V: 'static>(
    e: &Entity<InputState>,
    v: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let v: SharedString = v.into();
    e.update(cx, |i, cx| i.set_value(v, window, cx));
}

/// Vertical offset for popovers anchored under a [`layout::CONTROL_H`] control:
/// control height plus a 4 px gap (#348).
pub(super) const POPOVER_OFFSET: f32 = layout::CONTROL_H + 4.0;

/// Like `seiton_ui::menu::float`, but above modal dialogs (selects inside the torrent
/// dialogs). An outside press closes the open popover.
pub(super) fn float_top<V: SelectHost>(
    id: impl Into<ElementId>,
    card: Div,
    offset_y: f32,
    cx: &mut Context<V>,
) -> AnyElement {
    seiton_ui::menu::float_at(
        3,
        id,
        card,
        offset_y,
        cx.listener(|this: &mut V, _, _, cx| {
            *this.select_open() = None;
            cx.notify();
        }),
    )
}

/// A view that shows [`select_box`] popovers: the key of the open one (#126: the Torrents
/// page and the Settings page each keep their own).
pub(crate) trait SelectHost: 'static + Sized {
    fn select_open(&mut self) -> &mut Option<String>;
}

impl SelectHost for TorrentsPage {
    fn select_open(&mut self) -> &mut Option<String> {
        &mut self.ui.open
    }
}

type PickFn<V, T> = std::rc::Rc<dyn Fn(&mut V, T, &mut Window, &mut Context<V>)>;

#[allow(clippy::too_many_arguments)]
/// A select trigger with its popover. `key` identifies the popover in
/// `TorrentsUi::open`; picking an option calls `on_pick`.
pub(crate) fn select_box<V: SelectHost, T: Clone + PartialEq + 'static>(
    theme: &Theme,
    open_key: Option<&str>,
    key: impl Into<SharedString>,
    width: f32,
    current: &T,
    options: Vec<(T, SharedString)>,
    on_pick: impl Fn(&mut V, T, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    select_box_with_placeholder(
        theme,
        open_key,
        key,
        Some(width),
        width,
        current,
        options,
        "Select\u{2026}",
        on_pick,
        select_trigger,
        MenuAnchor::Below(POPOVER_OFFSET),
        cx,
    )
}

/// Where a [`select_box_with`] menu opens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum MenuAnchor {
    /// A free-standing card `offset_y` px below the trigger's top.
    Below(f32),
    /// Hung off the bottom edge of the field the trigger is fused into, sharing its outline:
    /// no top border, square top corners, as wide as the trigger plus the field's right border.
    /// Holds the trigger's height (the field's inner height): the menu is anchored to the
    /// trigger's top-left, so it starts that far down plus the field's bottom border.
    Attached(f32),
}

#[allow(clippy::too_many_arguments)]
/// [`select_box`] with its own trigger (`trigger(theme, label, open)`), opening at `anchor`.
pub(super) fn select_box_with<V: SelectHost, T: Clone + PartialEq + 'static>(
    theme: &Theme,
    open_key: Option<&str>,
    key: impl Into<SharedString>,
    width: f32,
    current: &T,
    options: Vec<(T, SharedString)>,
    on_pick: impl Fn(&mut V, T, &mut Window, &mut Context<V>) + 'static,
    trigger: impl FnOnce(&Theme, SharedString, bool) -> Div,
    anchor: MenuAnchor,
    cx: &mut Context<V>,
) -> AnyElement {
    select_box_with_placeholder(
        theme,
        open_key,
        key,
        Some(width),
        width,
        current,
        options,
        "Select\u{2026}",
        on_pick,
        trigger,
        anchor,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn select_box_with_placeholder<V: SelectHost, T: Clone + PartialEq + 'static>(
    theme: &Theme,
    open_key: Option<&str>,
    key: impl Into<SharedString>,
    trigger_width: Option<f32>,
    menu_width: f32,
    current: &T,
    options: Vec<(T, SharedString)>,
    placeholder: &'static str,
    on_pick: impl Fn(&mut V, T, &mut Window, &mut Context<V>) + 'static,
    trigger: impl FnOnce(&Theme, SharedString, bool) -> Div,
    anchor: MenuAnchor,
    cx: &mut Context<V>,
) -> AnyElement {
    let key: SharedString = key.into();
    let open = open_key == Some(key.as_ref());
    let label = options
        .iter()
        .find(|(v, _)| v == current)
        .map(|(_, l)| l.clone())
        .unwrap_or_else(|| placeholder.into());
    let on_pick: PickFn<V, T> = std::rc::Rc::new(on_pick);
    let k2 = key.clone();
    let mut el = div()
        .relative()
        .map(|el| match trigger_width {
            Some(w) => el.w(px(w)),
            None => el.w_full(),
        })
        .child(
            trigger(theme, label, open)
                .id(ElementId::from(SharedString::from(format!("sel-{key}"))))
                .on_click(cx.listener(move |this: &mut V, _, _, cx| {
                    let open = this.select_open();
                    *open = if open.as_deref() == Some(k2.as_ref()) {
                        None
                    } else {
                        Some(k2.to_string())
                    };
                    cx.notify();
                })),
        );
    if open {
        let card = match anchor {
            MenuAnchor::Below(_) => popover_card(theme).w(px(menu_width.max(160.0))),
            MenuAnchor::Attached(_) => popover_card(theme)
                .w(px(menu_width + 1.0))
                .border_t_0()
                .border_color(theme.border_strong)
                // The trigger's fill, so field and menu read as one control (frost keeps its glass).
                .when(!theme.is_frost(), |el| el.bg(theme.surface_raised))
                .rounded_none()
                .rounded_b(px(layout::CONTROL_RADIUS)),
        };
        let card = card
            .id(ElementId::from(SharedString::from(format!("selm-{key}"))))
            .max_h(px(320.0))
            .overflow_y_scroll()
            .children(options.into_iter().enumerate().map(|(i, (v, l))| {
                let f = on_pick.clone();
                let selected = &v == current;
                select_row(theme, l, selected)
                    // MENU_ITEM_RADIUS fits the 12 px card; the attached menu has the 6 px
                    // control radius, so its rows are tighter too.
                    .when(matches!(anchor, MenuAnchor::Attached(_)), |el| {
                        el.rounded(px(layout::CONTROL_RADIUS - 2.0))
                    })
                    .id(ElementId::from(SharedString::from(format!(
                        "selo-{key}-{i}"
                    ))))
                    .on_click(cx.listener(move |this: &mut V, _, window, cx| {
                        *this.select_open() = None;
                        f(this, v.clone(), window, cx);
                        cx.notify();
                    }))
            }));
        // `float_top` anchors to the trigger's top-left corner, so the offset is measured
        // from the trigger's top.
        let offset_y = match anchor {
            MenuAnchor::Below(y) => y,
            // Just under the field's bottom border, which serves as the card's top edge.
            MenuAnchor::Attached(trigger_h) => trigger_h + 1.0,
        };
        el = el.child(float_top(
            SharedString::from(format!("self-{key}")),
            div().child(card),
            offset_y,
            cx,
        ));
    }
    el.into_any_element()
}
