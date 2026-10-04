//! History page (HIST-01/02): the pending update queue, then the history log, with clear
//! actions behind confirmations.

use gpui::{
    Context, Div, ElementId, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use seiton_core::{EntryPatch, ScoreFormat};
use seiton_store::{HistoryKind, QueueAction};
use seiton_ui::badge::badge;
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::Icon;
use seiton_ui::theme::{Theme, hairline, layout, wash};
use seiton_ui::typography::ui_size;

use super::{empty_state, section_title};
use crate::shell::{Confirm, Shell};

/// "Episode 5 · Score 8 · Completed · Started 2024-01-02".
pub fn describe_patch(p: &EntryPatch, fmt: ScoreFormat) -> String {
    let mut parts = Vec::new();
    if let Some(n) = p.progress {
        parts.push(format!("Episode {n}"));
    }
    if let Some(s) = p.status {
        parts.push(seiton_core::format::list_status_name(s).to_string());
    }
    if let Some(s) = p.score {
        parts.push(format!("Score {}", fmt.format_or(s, "cleared")));
    }
    if let Some(r) = p.repeat {
        parts.push(format!("Rewatched {r}x"));
    }
    if let Some(d) = p.started_at {
        parts.push(format!("Started {}", d.display("cleared")));
    }
    if let Some(d) = p.completed_at {
        parts.push(format!("Completed {}", d.display("cleared")));
    }
    if p.notes.is_some() {
        parts.push("Notes".into());
    }
    if let Some(v) = p.private {
        parts.push(if v { "Private" } else { "Public" }.into());
    }
    parts.join(" · ")
}

fn line(
    theme: &Theme,
    key: String,
    title: SharedString,
    details: String,
    right: String,
    extra: Option<Div>,
) -> gpui::Stateful<Div> {
    div()
        .id(ElementId::from(SharedString::from(key)))
        .group("history-line")
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .px(px(10.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(hairline(0.05))
        .hover(|s| s.bg(wash(0.03)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(div().truncate().child(title))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_muted)
                        .truncate()
                        .child(details),
                ),
        )
        .children(extra)
        .child(
            div()
                .flex_none()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_faint)
                .child(right),
        )
}

impl Shell {
    /// HIST-03 "Merge": keep the queued changes locally without sending them; refused while
    /// an update is in flight.
    pub(crate) fn merge_queue(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            match s.services.store.queue_merge() {
                Ok(Some(n)) => {
                    s.queue_len = 0;
                    s.reload_list();
                    s.flash(format!("{n} queued changes kept locally."), false);
                }
                Ok(None) => s.flash("Please wait until the current update is sent.", false),
                Err(e) => s.flash(format!("Could not merge the queue: {e}"), true),
            }
            cx.notify();
        });
    }

    /// HIST-02: delete one history log row.
    fn remove_history_row(&mut self, id: i64, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            if let Err(e) = s.services.store.history_remove(id) {
                s.flash(format!("Could not remove the history entry: {e}"), true);
            }
            s.data_version += 1;
            cx.notify();
        });
    }

    pub(crate) fn history_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let state = self.state.read(cx);
        let store = &state.services.store;
        let fmt = state.score_format();
        let now = crate::state::AppState::now();
        let queue = store.queue_list().unwrap_or_default();
        let history = store.history_list(300).unwrap_or_default();
        let title = |id| {
            state.row(id).map(|r| r.title.clone()).unwrap_or_else(|| {
                store
                    .get_anime(id)
                    .ok()
                    .flatten()
                    .map(|a| state.title_of(&a))
                    .unwrap_or_else(|| format!("#{id}").into())
            })
        };

        let queue_items: Vec<_> = queue
            .iter()
            .map(|q| {
                let details = match q.action {
                    QueueAction::Delete => "Remove from list".to_string(),
                    QueueAction::Add => format!("Add · {}", describe_patch(&q.patch, fmt)),
                    QueueAction::Update => describe_patch(&q.patch, fmt),
                };
                let extra = q.last_error.as_ref().map(|e| {
                    div()
                        .min_w_0()
                        .max_w(gpui::relative(0.4))
                        .truncate()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.warning)
                        .child(format!("{} (try {})", e, q.attempts))
                });
                let right = if q.in_flight {
                    "sending...".to_string()
                } else {
                    seiton_core::format::format_relative_time(q.updated_at, now, "")
                };
                line(
                    theme,
                    format!("q-{}", q.id),
                    title(q.anime_id),
                    details,
                    right,
                    extra,
                )
            })
            .collect();
        let pending_remove = self.pages.history_remove;
        let history_rows: Vec<_> = history
            .iter()
            .map(|h| {
                let details = match h.kind {
                    HistoryKind::Add => format!("Added · {}", describe_patch(&h.details, fmt)),
                    HistoryKind::Remove => "Removed from list".to_string(),
                    HistoryKind::Update => describe_patch(&h.details, fmt),
                };
                (
                    h.id,
                    title(h.anime_id),
                    details,
                    seiton_core::format::format_relative_time(h.time, now, ""),
                )
            })
            .collect();
        // HIST-02: each log row can be removed, behind an inline confirmation.
        let history_items: Vec<_> = history_rows
            .into_iter()
            .map(|(hid, title, details, right)| {
                let actions = if pending_remove == Some(hid) {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(ui_size(layout::TEXT_SMALL))
                                .text_color(theme.text_muted)
                                .child("Remove this entry?"),
                        )
                        .child(
                            btn_ghost(theme, "Remove")
                                .text_color(theme.danger)
                                .py(px(3.0))
                                .id(("hist-remove-yes", hid as usize))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.pages.history_remove = None;
                                    this.remove_history_row(hid, cx);
                                })),
                        )
                        .child(
                            btn_ghost(theme, "Cancel")
                                .py(px(3.0))
                                .id(("hist-remove-no", hid as usize))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pages.history_remove = None;
                                    cx.notify();
                                })),
                        )
                } else {
                    div()
                        .opacity(0.0)
                        .group_hover("history-line", |s| s.opacity(1.0))
                        .child(
                            icon_button(theme, Icon::Trash, true)
                                .id(("hist-remove", hid as usize))
                                .tooltip(text_tooltip("Remove from history"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.pages.history_remove = Some(hid);
                                    cx.notify();
                                })),
                        )
                };
                line(
                    theme,
                    format!("h-{hid}"),
                    title,
                    details,
                    right,
                    Some(actions),
                )
            })
            .collect();
        let queue_len = queue.len();
        // HIST-03: no queue edits while an update is being sent.
        let busy = queue.iter().any(|q| q.in_flight)
            || matches!(state.activity, seiton_sync::Activity::Pushing { .. });
        let (has_queue, has_history) = (!queue_items.is_empty(), !history_items.is_empty());

        let mut body = div().flex().flex_col().gap(px(10.0));
        body = body.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(section_title(theme, "Queued for update"))
                .child(badge(theme, queue_len.to_string()))
                .child(div().flex_1())
                .when(has_queue, |el| {
                    el.child(btn_ghost(theme, "Synchronize now").id("sync-now").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.state.read(cx).services.sync.synchronize();
                        }),
                    ))
                    .child(if busy {
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_muted)
                            .child("Sending updates...")
                            .into_any_element()
                    } else {
                        btn_ghost(theme, "Clear queue...")
                            .id("clear-queue")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm = Some(Confirm::ClearQueue);
                                cx.notify();
                            }))
                            .into_any_element()
                    })
                }),
        );
        body = if has_queue {
            body.child(div().flex().flex_col().children(queue_items))
        } else {
            body.child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child("Every change has been sent to AniList."),
            )
        };
        body = body.child(
            div()
                .pt(px(12.0))
                .flex()
                .flex_row()
                .items_center()
                .child(section_title(theme, "History"))
                .child(div().flex_1())
                .when(has_history, |el| {
                    el.child(
                        btn_ghost(theme, "Clear history...")
                            .id("clear-history")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm = Some(Confirm::ClearHistory);
                                cx.notify();
                            })),
                    )
                }),
        );
        if has_history {
            body.child(div().flex().flex_col().children(history_items))
        } else {
            body.child(empty_state(
                theme,
                Icon::History,
                "No history yet",
                "Every change you make is recorded here.",
            ))
        }
    }
}
