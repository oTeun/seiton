//! Calendar for the date pickers: a month of days, a year of months or a page of years.
//!
//! [`calendar`] renders the contents only; mount it in a [`crate::menu::popover_card`]
//! (see the app's date picker) or inside an open menu. The caller owns the
//! [`CalendarView`] and wires every clickable part through `wire`.

use gpui::{
    Div, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString, Stateful,
    Styled as _, div, prelude::FluentBuilder as _, px,
};
use seiton_core::FuzzyDate;
use seiton_core::date::{days_from_civil, days_in_month};

use crate::button::{btn_ghost, icon_button};
use crate::icons::{Icon, icon};
use crate::theme::{Theme, layout, wash};
use crate::typography::ui_size;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const WEEKDAYS: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];
/// Years on one page of the year grid.
const YEAR_PAGE: i32 = 12;
const CELL_W: f32 = 30.0;
/// Width of the calendar contents (seven day cells and their gaps).
pub const CALENDAR_WIDTH: f32 = CELL_W * 7.0 + 2.0 * 6.0;

/// Which grid the calendar shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalendarMode {
    Days,
    Months,
    Years,
}

/// The month (and grid) on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CalendarView {
    pub year: i32,
    /// 1-12.
    pub month: u32,
    pub mode: CalendarMode,
    /// The first and last day that can be picked; the others are greyed out.
    pub range: Option<(FuzzyDate, FuzzyDate)>,
}

impl CalendarView {
    pub fn within(self, first: FuzzyDate, last: FuzzyDate) -> Self {
        Self {
            range: Some((first, last)),
            ..self
        }
    }

    fn can_pick(&self, date: FuzzyDate) -> bool {
        self.range
            .is_none_or(|(a, b)| days(a) <= days(date) && days(date) <= days(b))
    }

    /// Whether the page `delta` further has a day to pick.
    fn can_step(&self, delta: i32) -> bool {
        let to = self.step(delta);
        self.mode != CalendarMode::Days
            || self.range.is_none_or(|(a, b)| {
                let month = |d: FuzzyDate| (i32::from(d.year), u32::from(d.month));
                (month(a)..=month(b)).contains(&(to.year, to.month))
            })
    }

    /// Days of the month of `date`, or of `fallback` (today) when `date` has no year.
    /// A date with only a year opens on its year's month grid.
    pub fn around(date: FuzzyDate, fallback: FuzzyDate) -> Self {
        let (d, mode) = match (date.year, date.month) {
            (0, _) => (fallback, CalendarMode::Days),
            (_, 0) => (date, CalendarMode::Months),
            _ => (date, CalendarMode::Days),
        };
        Self {
            year: i32::from(d.year).max(1),
            month: u32::from(d.month).clamp(1, 12),
            mode,
            range: None,
        }
    }

    /// One page back (`-1`) or forward (`1`): a month, a year or a page of years.
    pub fn step(self, delta: i32) -> Self {
        let mut v = self;
        match self.mode {
            CalendarMode::Days => {
                let m = self.year * 12 + self.month as i32 - 1 + delta;
                v.year = m.div_euclid(12);
                v.month = m.rem_euclid(12) as u32 + 1;
            }
            CalendarMode::Months => v.year += delta,
            CalendarMode::Years => v.year += delta * YEAR_PAGE,
        }
        v.year = v.year.clamp(1, 9999);
        v
    }

    /// The title click: days -> months -> years -> days.
    fn zoom(self) -> Self {
        let mode = match self.mode {
            CalendarMode::Days => CalendarMode::Months,
            CalendarMode::Months => CalendarMode::Years,
            CalendarMode::Years => CalendarMode::Days,
        };
        Self { mode, ..self }
    }

    fn title(&self) -> String {
        match self.mode {
            CalendarMode::Days => format!("{} {}", MONTHS[self.month as usize - 1], self.year),
            CalendarMode::Months => self.year.to_string(),
            CalendarMode::Years => {
                let first = self.year - self.year.rem_euclid(YEAR_PAGE);
                format!("{first} – {}", first + YEAR_PAGE - 1)
            }
        }
    }
}

/// What a click in the calendar asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalendarAction {
    /// Show another month or grid.
    View(CalendarView),
    /// A day was picked.
    Pick(FuzzyDate),
    /// The Clear button.
    Clear,
}

/// The day count of a full date, to compare by.
fn days(d: FuzzyDate) -> i64 {
    days_from_civil(i64::from(d.year), d.month.into(), d.day.into())
}

/// Monday-based weekday (0 = Monday) of the first day of the month, and the month's length.
pub fn month_layout(year: i32, month: u32) -> (u32, u32) {
    let first = days_from_civil(i64::from(year), month, 1);
    // 1970-01-01 was a Thursday.
    let weekday = (first + 3).rem_euclid(7) as u32;
    (weekday, days_in_month(i64::from(year), month))
}

/// One grid cell: `selected` gets the accent plate, `current` (today, this month, this
/// year) accent text.
fn cell(theme: &Theme, label: impl Into<SharedString>, selected: bool, current: bool) -> Div {
    let text = theme.text;
    div()
        .h(px(28.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(layout::MENU_ITEM_RADIUS))
        .text_size(ui_size(layout::TEXT_BODY))
        .cursor_pointer()
        .when(selected, |el| {
            el.bg(theme.accent_strong)
                .text_color(theme.on_accent)
                .font_weight(gpui::FontWeight::MEDIUM)
        })
        .when(!selected && current, |el| {
            el.text_color(theme.accent)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .border_1()
                .border_color(theme.accent.opacity(0.5))
        })
        .when(!selected && !current, |el| el.text_color(text.opacity(0.9)))
        .when(!selected, |el| {
            el.hover(move |s| s.bg(wash(0.08)).text_color(text))
        })
        .child(label.into())
}

fn row() -> Div {
    div().flex().flex_row().gap(px(2.0))
}

/// The calendar contents for `view`, marking `selected` and `today`. With `clearable` a
/// Clear button sits under the grid. `wire` adds the click handler for an action.
pub fn calendar(
    theme: &Theme,
    view: CalendarView,
    selected: FuzzyDate,
    today: FuzzyDate,
    clearable: bool,
    wire: impl Fn(Stateful<Div>, CalendarAction) -> Stateful<Div>,
) -> Div {
    let (sel_y, sel_m, sel_d) = (
        i32::from(selected.year),
        u32::from(selected.month),
        u32::from(selected.day),
    );
    let (today_y, today_m, today_d) = (
        i32::from(today.year),
        u32::from(today.month),
        u32::from(today.day),
    );
    let step = |glyph: Icon, id: &'static str, delta: i32| {
        let can = view.can_step(delta);
        let button = icon_button(theme, glyph, can).id(id);
        if can {
            wire(button, CalendarAction::View(view.step(delta)))
        } else {
            button
        }
    };
    let header = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .pb(px(4.0))
        .child(step(Icon::ChevronLeft, "cal-prev", -1))
        .child(wire(
            div()
                .id("cal-title")
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(layout::CONTROL_RADIUS))
                .cursor_pointer()
                .text_size(ui_size(layout::TEXT_BODY))
                .font_weight(gpui::FontWeight::MEDIUM)
                .hover(|s| s.bg(wash(0.08)))
                .child(view.title())
                .when(view.mode != CalendarMode::Years, |el| {
                    el.child(
                        icon(Icon::ChevronDown)
                            .size(px(12.0))
                            .text_color(theme.text_muted),
                    )
                }),
            CalendarAction::View(view.zoom()),
        ))
        .child(step(Icon::ChevronRight, "cal-next", 1));

    let mut grid = div().flex().flex_col().gap(px(2.0));
    match view.mode {
        CalendarMode::Days => {
            grid = grid.child(row().children(WEEKDAYS.map(|w| {
                div()
                    .w(px(CELL_W))
                    .h(px(22.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(ui_size(layout::TEXT_TINY))
                    .text_color(theme.text_muted)
                    .child(w)
            })));
            let (lead, len) = month_layout(view.year, view.month);
            let this_month = |y: i32, m: u32| y == view.year && m == view.month;
            for week in 0..(lead + len).div_ceil(7) {
                grid = grid.child(row().children((0..7).map(|wd| {
                    let slot = week * 7 + wd;
                    if slot < lead || slot >= lead + len {
                        return div().w(px(CELL_W)).h(px(28.0)).into_any_element();
                    }
                    let d = slot - lead + 1;
                    let date = FuzzyDate::new(view.year as u16, view.month as u8, d as u8);
                    if !view.can_pick(date) {
                        return div()
                            .w(px(CELL_W))
                            .h(px(28.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(ui_size(layout::TEXT_BODY))
                            .text_color(theme.text_faint.opacity(0.5))
                            .child(d.to_string())
                            .into_any_element();
                    }
                    wire(
                        cell(
                            theme,
                            d.to_string(),
                            this_month(sel_y, sel_m) && sel_d == d,
                            this_month(today_y, today_m) && today_d == d,
                        )
                        .w(px(CELL_W))
                        .id(("cal-d", d as usize)),
                        CalendarAction::Pick(date),
                    )
                    .into_any_element()
                })));
            }
        }
        CalendarMode::Months => {
            for r in 0..4u32 {
                grid = grid.child(row().children((1..=3).map(|c| {
                    let m = r * 3 + c;
                    wire(
                        cell(
                            theme,
                            &MONTHS[m as usize - 1][..3],
                            sel_y == view.year && sel_m == m,
                            today_y == view.year && today_m == m,
                        )
                        .flex_1()
                        .h(px(36.0))
                        .id(("cal-m", m as usize)),
                        CalendarAction::View(CalendarView {
                            month: m,
                            mode: CalendarMode::Days,
                            ..view
                        }),
                    )
                })));
            }
        }
        CalendarMode::Years => {
            let first = view.year - view.year.rem_euclid(YEAR_PAGE);
            for r in 0..4 {
                grid = grid.child(row().children((0..3).map(|c| {
                    let y = first + r * 3 + c;
                    wire(
                        cell(theme, y.to_string(), sel_y == y, today_y == y)
                            .flex_1()
                            .h(px(36.0))
                            .id(("cal-y", y as usize)),
                        CalendarAction::View(CalendarView {
                            year: y,
                            mode: CalendarMode::Months,
                            ..view
                        }),
                    )
                })));
            }
        }
    }

    div()
        .w(px(CALENDAR_WIDTH))
        .flex()
        .flex_col()
        .child(header)
        .child(grid)
        .when(clearable, |el| {
            el.child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .pt(px(4.0))
                    .child(wire(
                        btn_ghost(theme, "Clear").id("cal-clear"),
                        CalendarAction::Clear,
                    )),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_layout_is_monday_based() {
        // 2026-10-01 is a Thursday; 2024-02 is a leap February starting on Thursday.
        assert_eq!(month_layout(2026, 10), (3, 31));
        assert_eq!(month_layout(2024, 2), (3, 29));
        // 2024-01-01 was a Monday.
        assert_eq!(month_layout(2024, 1), (0, 31));
    }

    #[test]
    fn step_wraps_months_and_pages() {
        let v = CalendarView {
            year: 2026,
            month: 1,
            mode: CalendarMode::Days,
            range: None,
        };
        assert_eq!((v.step(-1).year, v.step(-1).month), (2025, 12));
        assert_eq!((v.step(12).year, v.step(12).month), (2027, 1));
        let y = CalendarView {
            mode: CalendarMode::Years,
            ..v
        };
        assert_eq!(y.step(1).year, 2038);
    }

    #[test]
    fn a_range_limits_days_and_months() {
        let date = |m, d| FuzzyDate::new(2026, m, d);
        let v = CalendarView::around(date(12, 27), date(12, 27)).within(date(12, 20), date(12, 31));
        assert!(v.can_pick(date(12, 20)) && v.can_pick(date(12, 31)));
        assert!(!v.can_pick(date(12, 19)) && !v.can_pick(date(11, 25)));
        assert!(!v.can_step(-1) && !v.can_step(1));
        let v = v.within(date(12, 20), FuzzyDate::new(2027, 1, 17));
        assert!(v.can_step(1) && !v.can_step(-1) && !v.step(1).can_step(1));
        assert!(CalendarView::around(date(12, 27), date(12, 27)).can_step(-1));
    }

    #[test]
    fn around_opens_on_the_known_part() {
        let today = FuzzyDate::new(2026, 10, 3);
        let v = CalendarView::around(FuzzyDate::EMPTY, today);
        assert_eq!((v.year, v.month, v.mode), (2026, 10, CalendarMode::Days));
        let v = CalendarView::around(FuzzyDate::new(2019, 0, 0), today);
        assert_eq!((v.year, v.mode), (2019, CalendarMode::Months));
        let v = CalendarView::around(FuzzyDate::new(2019, 4, 0), today);
        assert_eq!((v.year, v.month, v.mode), (2019, 4, CalendarMode::Days));
    }
}
