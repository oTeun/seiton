//! Airing schedule page (AIR-01..05): a week of day columns in local time, from the cached
//! schedule (list entries), with "as of" stamp offline and prev/next week.

use chrono::{Datelike as _, Duration, Local, TimeZone as _};
use gpui::{
    Context, Div, ElementId, InteractiveElement as _, IntoElement as _, MouseButton,
    MouseDownEvent, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    div, prelude::FluentBuilder as _, px,
};
use seiton_core::FuzzyDate;
use seiton_sync::Connectivity;
use seiton_ui::badge::notice_chip;
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::icons::Icon;
use seiton_ui::menu::date_trigger;
use seiton_ui::theme::{Theme, hairline, layout, wash};
use seiton_ui::typography::ui_size;

use super::empty_state;
use crate::date_picker::date_popover;
use crate::shell::{ContextMenu, Shell};

/// "in 3h 20m", "in 2d 4h", "2h ago".
pub fn relative_airing(at: i64, now: i64) -> String {
    let d = at - now;
    let (abs, future) = (d.abs(), d >= 0);
    let text = if abs >= 86_400 {
        format!("{}d {}h", abs / 86_400, (abs % 86_400) / 3600)
    } else if abs >= 3600 {
        format!("{}h {}m", abs / 3600, (abs % 3600) / 60)
    } else {
        format!("{}m", (abs / 60).max(1))
    };
    if future {
        format!("in {text}")
    } else {
        format!("{text} ago")
    }
}

fn local_date(t: i64) -> chrono::NaiveDate {
    Local
        .timestamp_opt(t, 0)
        .single()
        .unwrap_or_else(Local::now)
        .date_naive()
}

/// Unix seconds of local midnight on `date` (days are 23 or 25 hours around DST changes,
/// so day boundaries are never `start + n * 86_400`).
fn local_midnight(date: chrono::NaiveDate) -> i64 {
    // Zones that switch DST at midnight skip 00:00; the day then starts at 01:00.
    let midnight = date.and_time(chrono::NaiveTime::MIN);
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .or_else(|| {
            Local
                .from_local_datetime(&(midnight + Duration::hours(1)))
                .earliest()
        })
        .map_or_else(|| midnight.and_utc().timestamp(), |t| t.timestamp())
}

/// Local midnights Monday through the next Monday of the week `offset` weeks from now.
fn week_bounds(now: i64, offset: i32) -> [i64; 8] {
    let today = local_date(now);
    let monday = today - Duration::days(today.weekday().num_days_from_monday() as i64)
        + Duration::weeks(offset as i64);
    std::array::from_fn(|i| local_midnight(monday + Duration::days(i as i64)))
}

/// Weeks from the current week to the week of `date`.
fn week_offset(now: i64, date: FuzzyDate) -> Option<i32> {
    let monday =
        |d: chrono::NaiveDate| d - Duration::days(d.weekday().num_days_from_monday() as i64);
    let picked =
        chrono::NaiveDate::from_ymd_opt(date.year.into(), date.month.into(), date.day.into())?;
    let weeks = (monday(picked) - monday(local_date(now))).num_weeks();
    i32::try_from(weeks).ok()
}

impl Shell {
    /// The week range label, opening a calendar that jumps to the week of the picked day.
    fn week_picker(
        &self,
        theme: &Theme,
        label: String,
        week_start: i64,
        cx: &mut Context<Self>,
    ) -> Div {
        const KEY: &str = "schedule-week";
        let d = local_date(week_start);
        let monday = FuzzyDate::new(d.year() as u16, d.month() as u8, d.day() as u8);
        let open = self.dates.view(KEY);
        div()
            .relative()
            .child(
                date_trigger(theme, label, open.is_some())
                    .id(KEY)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dates.toggle(KEY, monday);
                        cx.notify();
                    })),
            )
            .when_some(open, |el, view| {
                el.child(date_popover(
                    theme,
                    KEY,
                    view,
                    FuzzyDate::EMPTY,
                    false,
                    34.0,
                    |this: &mut Self| &mut this.dates,
                    |this, date, _, cx| {
                        if let Some(w) = week_offset(crate::state::AppState::now(), date) {
                            this.pages.search.schedule_week = w;
                            cx.notify();
                        }
                    },
                    cx,
                ))
            })
    }

    pub(crate) fn load_schedule(&mut self, cx: &mut Context<Self>) {
        self.refresh_schedule(false, cx);
    }

    pub(crate) fn refresh_schedule(&mut self, force: bool, cx: &mut Context<Self>) {
        let sync = self.state.read(cx).services.sync.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move { sync.refresh_schedule(force).await });
        cx.spawn(async move |this, cx| {
            if let Ok(Err(e)) = task.await
                && !e.is_offline()
            {
                let _ = this.update(cx, |this, cx| {
                    this.state.update(cx, |s, cx| {
                        s.flash(format!("Could not load the schedule: {e}"), true);
                        cx.notify();
                    })
                });
            }
        })
        .detach();
    }

    /// AIR-02: fetch every airing anime of the shown week.
    fn load_all_airing(&mut self, cx: &mut Context<Self>) {
        let offset = self.pages.search.schedule_week;
        if self.pages.search.all_airing_week == Some(offset) || self.pages.search.all_airing_busy {
            return;
        }
        let now = crate::state::AppState::now();
        let bounds = week_bounds(now, offset);
        let sync = self.state.read(cx).services.sync.clone();
        self.pages.search.all_airing_busy = true;
        let task =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { sync.airing_all(bounds[0], bounds[7]).await },
            );
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let st = &mut this.pages.search;
                st.all_airing_busy = false;
                match result {
                    Ok(Ok(entries)) => {
                        st.all_airing = entries;
                        st.all_airing_week = Some(offset);
                    }
                    Ok(Err(e)) => this.state.update(cx, |s, _| {
                        s.flash(format!("Could not load airing anime: {e}"), true)
                    }),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn schedule_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let now = crate::state::AppState::now();
        let offset = self.pages.search.schedule_week;
        let bounds = week_bounds(now, offset);
        let (start, end) = (bounds[0], bounds[7]);
        let show_all = self.pages.search.show_all_airing;
        if show_all {
            self.load_all_airing(cx);
        }
        let filter = self.filter.clone();
        let state = self.state.read(cx);
        // (anime, title, episode, airing time, progress when on the list)
        let rows: Vec<(seiton_core::AnimeId, SharedString, u32, i64, Option<u32>)> = if show_all {
            self.pages
                .search
                .all_airing
                .iter()
                .filter(|e| e.airing_at >= start && e.airing_at < end)
                .filter_map(|e| {
                    let row = state.row(e.media_id);
                    let title = row
                        .map(|r| r.title.clone())
                        .or_else(|| e.anime.as_ref().map(|a| state.title_of(a)))?;
                    if !filter.is_empty() && !title.to_lowercase().contains(filter.as_ref()) {
                        return None;
                    }
                    Some((
                        e.media_id,
                        title,
                        e.episode,
                        e.airing_at,
                        row.map(|r| r.entry.progress),
                    ))
                })
                .collect()
        } else {
            state
                .services
                .store
                .airing_between(start, end)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|a| {
                    let r = state.row(a.anime_id)?;
                    Some((
                        a.anime_id,
                        r.title.clone(),
                        a.episode,
                        a.airing_at,
                        Some(r.entry.progress),
                    ))
                })
                .collect()
        };
        let fetched = state.services.store.airing_fetched_at().ok().flatten();
        let offline = state.connectivity == Connectivity::Offline;
        let today = local_midnight(local_date(now));

        let label = |t: i64| {
            Local
                .timestamp_opt(t, 0)
                .single()
                .map_or(String::new(), |d| d.format("%a %e %b").to_string())
        };
        let nav = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                icon_button(theme, Icon::ChevronLeft, true)
                    .id("week-prev")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pages.search.schedule_week -= 1;
                        cx.notify();
                    })),
            )
            .child(self.week_picker(
                theme,
                format!("{} – {}", label(start), label(end - 1)),
                start,
                cx,
            ))
            .child(
                icon_button(theme, Icon::ChevronRight, true)
                    .id("week-next")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pages.search.schedule_week += 1;
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child("Show all airing")
                    .child(
                        seiton_ui::toggle::toggle_switch(theme, "all-airing", show_all)
                            .id("all-airing-switch")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pages.search.show_all_airing =
                                    !this.pages.search.show_all_airing;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                btn_ghost(theme, "Refresh")
                    .id("schedule-refresh")
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_schedule(true, cx))),
            );

        let mut body = div().flex().flex_col().gap(px(12.0)).child(nav);
        if offline {
            let stamp = fetched.map_or("never".to_string(), |f| {
                seiton_core::format::format_relative_time(f, now, "never")
            });
            body = body.child(notice_chip(
                theme,
                true,
                format!("Offline: showing the schedule as of {stamp}."),
            ));
        }
        if rows.is_empty() {
            return body.child(empty_state(
                theme,
                Icon::Calendar,
                "Nothing airing",
                "Airing times of the shows you are watching or planning appear here.",
            ));
        }

        let mut columns = Vec::new();
        for day in 0..7 {
            let (d0, d1) = (bounds[day], bounds[day + 1]);
            let is_today = d0 == today;
            let items: Vec<_> = rows
                .iter()
                .filter(|r| r.3 >= d0 && r.3 < d1)
                .cloned()
                .collect();
            let mut col = div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .p(px(8.0))
                .rounded(px(layout::PANEL_RADIUS))
                .border_1()
                .border_color(if is_today {
                    theme.accent.opacity(0.5)
                } else {
                    hairline(0.06)
                })
                .when(is_today, |el| el.bg(theme.accent_strong.opacity(0.06)))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(if is_today {
                            theme.text
                        } else {
                            theme.text_muted
                        })
                        .child(label(d0)),
                );
            if items.is_empty() {
                col = col.child(
                    div()
                        .px(px(6.0))
                        .text_size(ui_size(layout::TEXT_TINY))
                        .text_color(theme.text_faint)
                        .child("No episodes"),
                );
            }
            for (id, title, ep, at, progress) in items {
                let in_list = progress.is_some();
                let progress = progress.unwrap_or(u32::MAX);
                let time = Local
                    .timestamp_opt(at, 0)
                    .single()
                    .map_or(String::new(), |d| d.format("%H:%M").to_string());
                let aired = at <= now;
                // Watched-behind: an aired episode more than one past progress.
                let behind = in_list && aired && ep > progress.saturating_add(1);
                col = col.child(
                    div()
                        .id(ElementId::from(SharedString::from(format!(
                            "air-{}-{ep}",
                            id.0
                        ))))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .p(px(6.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(wash(0.05)))
                        .child(
                            div()
                                .text_size(ui_size(layout::TEXT_SMALL))
                                .line_height(ui_size(15.0))
                                .max_h(ui_size(30.0))
                                .overflow_hidden()
                                .text_color(if aired { theme.text_muted } else { theme.text })
                                .when(show_all && in_list, |el| {
                                    el.font_weight(gpui::FontWeight::SEMIBOLD)
                                })
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(ui_size(layout::TEXT_TINY))
                                .truncate()
                                .text_color(if behind {
                                    theme.warning
                                } else {
                                    theme.text_faint
                                })
                                .child(format!("{time} · Ep {ep} · {}", relative_airing(at, now))),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.open_details(id, cx)))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                this.open_menu(
                                    ContextMenu {
                                        anime: id,
                                        position: ev.position,
                                    },
                                    cx,
                                )
                            }),
                        ),
                );
            }
            columns.push(col.into_any_element());
        }
        body.child(
            div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(8.0))
                .children(columns),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{local_date, relative_airing, week_bounds, week_offset};
    use chrono::Datelike as _;
    use seiton_core::FuzzyDate;

    #[test]
    fn week_is_seven_local_days_from_monday() {
        let now = 1_727_700_000; // late September 2024
        let b = week_bounds(now, 0);
        assert!(b[0] <= now && now < b[7]);
        for w in b.windows(2) {
            let len = w[1] - w[0];
            assert!((82_800..=90_000).contains(&len), "day of {len} s");
        }
        assert_eq!(local_date(b[0]).weekday(), chrono::Weekday::Mon);
        assert_eq!(week_bounds(now, 1)[0], b[7]);
    }

    #[test]
    fn picked_day_maps_to_its_week() {
        let now = 1_727_700_000; // late September 2024
        let d = |t: i64| {
            let d = local_date(t);
            FuzzyDate::new(d.year() as u16, d.month() as u8, d.day() as u8)
        };
        for offset in [-60, -1, 0, 1, 3] {
            let b = week_bounds(now, offset);
            assert_eq!(week_offset(now, d(b[0])), Some(offset));
            assert_eq!(week_offset(now, d(b[6])), Some(offset));
        }
        assert_eq!(week_offset(now, FuzzyDate::new(2024, 2, 30)), None);
    }

    #[test]
    fn relative() {
        assert_eq!(relative_airing(3700, 0), "in 1h 1m");
        assert_eq!(relative_airing(0, 90_000), "1d 1h ago");
        assert_eq!(relative_airing(10, 0), "in 1m");
    }
}
