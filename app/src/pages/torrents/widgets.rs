//! Shared widgets and formatting helpers for the Torrents pages and Settings > Torrents.

use gpui::{
    AnyElement, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::text_input;
use seiton_ui::menu::{popover_card, select_row, select_trigger};
use seiton_ui::theme::{Theme, hairline, ink, layout};
use seiton_ui::typography::ui_size;

use super::TorrentsPage;
use crate::pages::text_field;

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
        .child(text.into())
}

/// A small rounded state label; `color` tints text and fill (redesign: state on the right).
pub(super) fn state_pill(
    theme: &Theme,
    text: impl Into<SharedString>,
    color: Option<gpui::Hsla>,
) -> Div {
    let c = color.unwrap_or(theme.text_muted);
    div()
        .flex_none()
        .px(px(8.0))
        .py(px(2.0))
        .rounded_full()
        .text_size(ui_size(layout::TEXT_SMALL))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(c)
        .bg(if color.is_some() {
            c.opacity(0.13)
        } else {
            ink(0.06)
        })
        .child(text.into())
}

/// Label above a control (dialog forms).
pub(super) fn labeled(theme: &Theme, label: &str, control: impl gpui::IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .min_w_0()
        .child(
            div()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .child(SharedString::from(label.to_string())),
        )
        .child(control)
}

/// A local clock time: "14:05" today, "Mon 14:05" within a week, else "Oct 21 14:05". The
/// status lines show times rather than counting down, so nothing redraws every second (8.11.4).
pub(crate) fn clock_time(unix: i64, now: i64) -> String {
    use chrono::{Local, TimeZone as _};
    let (Some(at), Some(today)) = (
        Local.timestamp_opt(unix, 0).single(),
        Local.timestamp_opt(now, 0).single(),
    ) else {
        return String::new();
    };
    let days = (at.date_naive() - today.date_naive()).num_days();
    match days {
        0 => at.format("%H:%M").to_string(),
        -6..=6 => at.format("%a %H:%M").to_string(),
        _ => at.format("%b %-d %H:%M").to_string(),
    }
}

/// `MM:SS` or `HH:MM:SS` (Taiga `ToTimeString`).
pub(super) fn countdown(secs: i64) -> String {
    let s = secs.max(0);
    let (h, m, s) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Comma-separated list -> trimmed non-empty entries.
pub(super) fn split_list(s: &str, sep: char) -> Vec<String> {
    s.split(sep)
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

/// The Feed tab's search field; Enter runs the feed search (an empty field ends it).
pub(super) fn feed_search_field(
    window: &mut Window,
    cx: &mut Context<TorrentsPage>,
) -> Entity<InputState> {
    let field = text_field(window, cx, "Search feed");
    cx.subscribe_in(&field, window, |this, field, ev: &InputEvent, _, cx| {
        if let InputEvent::PressEnter { .. } = ev {
            let text = read_input(field, cx);
            this.tor_svc(cx).search(&text);
            cx.notify();
        }
    })
    .detach();
    field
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

#[allow(clippy::too_many_arguments)]
/// [`select_box`] that stretches to its parent's width (`w_full`), with a `menu_width` popover
/// (#348).
pub(super) fn select_box_full<V: SelectHost, T: Clone + PartialEq + 'static>(
    theme: &Theme,
    open_key: Option<&str>,
    key: impl Into<SharedString>,
    menu_width: f32,
    current: &T,
    options: Vec<(T, SharedString)>,
    on_pick: impl Fn(&mut V, T, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    select_box_with_placeholder(
        theme,
        open_key,
        key,
        None,
        menu_width,
        current,
        options,
        "Select\u{2026}",
        on_pick,
        select_trigger,
        MenuAnchor::Below(POPOVER_OFFSET),
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn select_box_placeholder<V: SelectHost, T: Clone + PartialEq + 'static>(
    theme: &Theme,
    open_key: Option<&str>,
    key: impl Into<SharedString>,
    width: f32,
    current: &T,
    options: Vec<(T, SharedString)>,
    placeholder: &'static str,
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
        placeholder,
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

/// Short client name for the header chip and section titles.
pub(super) fn client_short(c: seiton_torrent::ClientKind) -> &'static str {
    match c {
        seiton_torrent::ClientKind::External => "External app",
        c => c.label(),
    }
}

/// Small uppercase section title with an optional control on the right (redesign).
pub(super) fn section_head(theme: &Theme, title: &str, right: Option<AnyElement>) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(2.0))
        .child(
            div()
                .flex_1()
                .text_size(ui_size(layout::TEXT_TINY))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_faint)
                .child(SharedString::from(seiton_ui::menu::tracked_upper(title))),
        )
        .children(right)
}

/// A bordered list card for the Downloads, Archive and rule lists.
pub(super) fn list_card(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(layout::CARD_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_card)
        .overflow_hidden()
}

/// A text input with a label (dialog forms).
pub(super) fn input_field(theme: &Theme, label: &str, e: &Entity<InputState>) -> Div {
    labeled(theme, label, text_input(theme, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_times_name_the_day_only_when_needed() {
        let now = chrono::Local::now().timestamp();
        let today = clock_time(now, now);
        assert_eq!(today.len(), 5, "{today}");
        assert!(today.contains(':'));
        let in_two_days = clock_time(now + 2 * 86_400, now);
        assert_eq!(in_two_days.len(), 9, "{in_two_days}");
        assert!(clock_time(now - 30 * 86_400, now).len() > 9);
    }
}
