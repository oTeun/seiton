//! Date pickers: a trigger that opens a calendar popover. Every view that has pickers keeps
//! one [`DatePickers`] (one popover open at a time).

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _,
};
use seiton_core::FuzzyDate;
use seiton_ui::calendar::{CalendarAction, CalendarView, calendar};
use seiton_ui::menu::{date_trigger, popover_card};
use seiton_ui::theme::{Theme, layout};

use crate::state::AppState;

/// Which date picker is open and the month it shows.
#[derive(Default)]
pub struct DatePickers {
    open: Option<(SharedString, CalendarView)>,
    /// The popover a click outside just closed, so the same click on its trigger does not
    /// reopen it.
    closed: Option<(SharedString, Instant)>,
}

impl DatePickers {
    /// The calendar view of picker `key`, when it is open.
    pub fn view(&self, key: &str) -> Option<CalendarView> {
        self.open
            .as_ref()
            .filter(|(k, _)| k.as_ref() == key)
            .map(|(_, v)| *v)
    }

    /// Whether any picker is open.
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Open `key` on the month of `around` (today when empty), or close it when open.
    pub fn toggle(&mut self, key: impl Into<SharedString>, around: FuzzyDate) {
        let key = key.into();
        let just_closed = self
            .closed
            .take()
            .is_some_and(|(k, at)| k == key && at.elapsed() < Duration::from_millis(400));
        if self.view(&key).is_some() || just_closed {
            self.open = None;
        } else {
            self.open_at(key, CalendarView::around(around, AppState::today()));
        }
    }

    /// Open `key` showing `view`.
    pub fn open_at(&mut self, key: impl Into<SharedString>, view: CalendarView) {
        self.open = Some((key.into(), view));
        self.closed = None;
    }

    /// Show another month in the open picker.
    pub fn set_view(&mut self, view: CalendarView) {
        if let Some((_, v)) = self.open.as_mut() {
            *v = view;
        }
    }

    /// Close the open picker; true when one was open (for Esc).
    pub fn close(&mut self) -> bool {
        self.open.take().is_some()
    }

    fn dismiss(&mut self) {
        if let Some((k, _)) = self.open.take() {
            self.closed = Some((k, Instant::now()));
        }
    }
}

pub type PickFn<T> = Rc<dyn Fn(&mut T, FuzzyDate, &mut Window, &mut Context<T>)>;

/// Click handler for a calendar action of the picker in `pickers(view)`: navigation
/// stays open, a pick (or Clear, as an empty date) closes it and calls `on_pick`.
pub fn wire_calendar<T: 'static>(
    el: gpui::Stateful<gpui::Div>,
    action: CalendarAction,
    pickers: fn(&mut T) -> &mut DatePickers,
    on_pick: PickFn<T>,
    cx: &Context<T>,
) -> gpui::Stateful<gpui::Div> {
    el.on_click(cx.listener(move |this, _, window, cx| {
        match action {
            CalendarAction::View(v) => pickers(this).set_view(v),
            CalendarAction::Pick(d) => {
                pickers(this).close();
                on_pick(this, d, window, cx);
            }
            CalendarAction::Clear => {
                pickers(this).close();
                on_pick(this, FuzzyDate::EMPTY, window, cx);
            }
        }
        cx.notify();
    }))
}

/// The calendar popover of an open picker, `offset_y` px below the top-left of its
/// (relative) parent. Mounted above dialogs.
#[allow(clippy::too_many_arguments)]
pub fn date_popover<T: 'static>(
    theme: &Theme,
    key: &str,
    view: CalendarView,
    selected: FuzzyDate,
    clearable: bool,
    offset_y: f32,
    pickers: fn(&mut T) -> &mut DatePickers,
    on_pick: impl Fn(&mut T, FuzzyDate, &mut Window, &mut Context<T>) + 'static,
    cx: &mut Context<T>,
) -> AnyElement {
    let on_pick: PickFn<T> = Rc::new(on_pick);
    let today = AppState::today();
    let cal = calendar(theme, view, selected, today, clearable, |el, action| {
        wire_calendar(el, action, pickers, on_pick.clone(), cx)
    });
    let card = popover_card(theme).child(cal);
    seiton_ui::menu::float_at(
        3,
        SharedString::from(format!("date-pop-{key}")),
        card,
        offset_y,
        cx.listener(move |this, _, _, cx| {
            pickers(this).dismiss();
            cx.notify();
        }),
    )
}

/// A date field: shows `value` (or `placeholder`) and opens a calendar to change it. It fills
/// its parent's width, so a pair of fields can share a row (#348).
#[allow(clippy::too_many_arguments)]
pub fn date_field<T: 'static>(
    theme: &Theme,
    key: &'static str,
    open: Option<CalendarView>,
    value: FuzzyDate,
    placeholder: &str,
    pickers: fn(&mut T) -> &mut DatePickers,
    on_pick: impl Fn(&mut T, FuzzyDate, &mut Window, &mut Context<T>) + 'static,
    cx: &mut Context<T>,
) -> AnyElement {
    div()
        .relative()
        .w_full()
        .child(
            date_trigger(theme, value.display(placeholder), open.is_some())
                .id(key)
                .when(value.is_empty(), |el| el.text_color(theme.text_muted))
                .on_click(cx.listener(move |this, _, _, cx| {
                    pickers(this).toggle(key, value);
                    cx.notify();
                })),
        )
        .when_some(open, |el, view| {
            el.child(date_popover(
                theme,
                key,
                view,
                value,
                !value.is_empty(),
                layout::CONTROL_H + 4.0,
                pickers,
                on_pick,
                cx,
            ))
        })
        .into_any_element()
}
