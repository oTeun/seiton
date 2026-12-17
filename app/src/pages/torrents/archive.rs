//! Archive tab (TOR-07, 16): downloaded and discarded torrent history with search and filters.

use gpui::{
    Context, Div, ElementId, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::Icon;
use seiton_ui::input::search_field;
use seiton_ui::theme::{Theme, hairline, ink, layout};
use seiton_ui::typography::ui_size;

use super::widgets::{caption, list_card, read_input, state_pill};
use super::{TorConfirm, TorrentsPage};
use crate::pages::empty_state;
use crate::state::AppState;

/// Readable archive reason (`downloaded`, `discarded`, `discard_all`, `rule`).
fn archive_reason_label(theme: &Theme, reason: &str) -> (String, Option<gpui::Hsla>) {
    match reason {
        "downloaded" => ("Downloaded".into(), Some(theme.success)),
        "discarded" => ("Skipped".into(), None),
        "discard_all" => ("Skipped with anime".into(), None),
        "rule" => ("Auto-downloaded".into(), Some(theme.accent)),
        other => (other.to_string(), None),
    }
}

impl TorrentsPage {
    pub(super) fn archive_tab(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let filter = read_input(&self.ui.archive_filter, cx).to_lowercase();
        let reason = self.ui.archive_reason;
        // Shared with the cache; each row's lowercase title, day and time are ready (#253).
        let archive = self.state.read(cx).torrent.archive.clone();
        let offset = chrono::Local::now().offset().local_minus_utc();
        let now = AppState::now();
        let today = seiton_torrent::util::format_local(now, offset);
        let yesterday = seiton_torrent::util::format_local(now - 86_400, offset);
        let total = archive.len();
        let shown = archive
            .iter()
            .filter(|row| filter.is_empty() || row.title_lower.contains(&filter))
            .filter(|row| match reason {
                None => true,
                Some("discarded") => {
                    row.entry.reason == "discarded" || row.entry.reason == "discard_all"
                }
                Some(r) => row.entry.reason == r,
            })
            .take(500);
        let mut list = list_card(theme);
        let mut last_day = String::new();
        let mut none_shown = true;
        for row in shown {
            none_shown = false;
            let e = &row.entry;
            let id = e.id;
            // Rows are grouped by the day.
            let (day, time) = row.day_time(offset);
            let day = day.as_ref();
            if day != last_day {
                last_day = day.to_string();
                let label = if today.starts_with(day) {
                    "Today".to_string()
                } else if yesterday.starts_with(day) {
                    "Yesterday".to_string()
                } else {
                    day.to_string()
                };
                list = list.child(
                    div()
                        .px(px(16.0))
                        .pt(px(14.0))
                        .pb(px(6.0))
                        .text_size(ui_size(layout::TEXT_TINY))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_faint)
                        .child(SharedString::from(seiton_ui::menu::tracked_upper(&label))),
                );
            }
            let (label, color) = archive_reason_label(theme, &e.reason);
            list = list.child(
                div()
                    .group("arch-row")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(16.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(hairline(0.05))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(e.title.clone())),
                    )
                    .child(
                        div()
                            .opacity(0.0)
                            .group_hover("arch-row", |s| s.opacity(1.0))
                            .child(
                                icon_button(theme, Icon::Trash, true)
                                    .id(ElementId::from(SharedString::from(format!(
                                        "arch-rm-{id}"
                                    ))))
                                    .tooltip(text_tooltip(
                                        "Remove from the archive; it may show up in the feed again",
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.tor_svc(cx).archive_remove(&[id]);
                                    })),
                            ),
                    )
                    .child(state_pill(theme, label, color))
                    .child(
                        caption(theme, SharedString::from(time.to_string()))
                            .w(px(44.0))
                            .flex_none()
                            .flex()
                            .justify_end(),
                    ),
            );
        }
        let reasons: [(Option<&'static str>, &'static str); 4] = [
            (None, "All"),
            (Some("downloaded"), "Downloaded"),
            (Some("discarded"), "Skipped"),
            (Some("rule"), "Auto-downloaded"),
        ];
        let mut seg = div()
            .flex()
            .flex_row()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(layout::CONTROL_RADIUS + 2.0))
            .bg(ink(0.06));
        for (i, (r, l)) in reasons.into_iter().enumerate() {
            let on = r == reason;
            seg = seg.child(
                div()
                    .id(ElementId::from(SharedString::from(format!("arch-r-{i}"))))
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(layout::CONTROL_RADIUS))
                    .cursor_pointer()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(if on { theme.text } else { theme.text_muted })
                    .when(on, |el| el.bg(theme.surface_card))
                    .child(SharedString::new_static(l))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ui.archive_reason = r;
                        cx.notify();
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(260.0))
                            .child(search_field(theme, &self.ui.archive_filter)),
                    )
                    .child(seg)
                    .child(div().flex_1())
                    .child(
                        btn_ghost(theme, "Refresh")
                            .id("arch-refresh")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |s, _| {
                                    s.torrent.archive = crate::torrent_service::archive_rows(
                                        s.services.torrents.archive(),
                                    )
                                });
                                cx.notify();
                            })),
                    )
                    .when(total > 0, |el| {
                        el.child(
                            btn_ghost(theme, "Clear all...")
                                .id("arch-clear")
                                .text_color(theme.danger)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ui.confirm = Some(TorConfirm::ClearArchive);
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(if none_shown {
                empty_state(
                    theme,
                    Icon::History,
                    if total == 0 {
                        "The archive is empty"
                    } else {
                        "Nothing matches"
                    },
                    "",
                )
            } else {
                list
            })
            .when(total > 0, |el| {
                let word = if total == 1 { "torrent" } else { "torrents" };
                el.child(caption(
                    theme,
                    format!(
                        "{total} handled {word}. Archived torrents stay discarded in the feed."
                    ),
                ))
            })
    }
}
