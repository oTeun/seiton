//! History page (HIST-01/02/03): a sync card with the changes still waiting for AniList, then
//! the history log grouped by period, with clear actions behind confirmations.
//!
//! Being offline is a normal state: queued changes show as a grey "Waiting". Only a change
//! AniList refused while we were online is drawn as Rejected, in the warning colour.

use std::collections::HashMap;

use chrono::{Datelike as _, Local, NaiveDate};
use gpui::{
    Context, Div, Hsla, ImageSource, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use seiton_core::{Anime, AnimeId, EntryPatch, ScoreFormat};
use seiton_store::{HistoryKind, HistoryRow, QueueAction};
use seiton_sync::{Activity, AuthState, Connectivity};
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::loader::spinner;
use seiton_ui::menu::{float, menu_row, menu_separator, popover_card};
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, hairline, layout, wash};
use seiton_ui::typography::ui_size;

use super::{empty_state, section_title};
use crate::shell::{Confirm, Shell};

/// History rows the page shows (of `AppState::history`); the footer says so when the log is
/// cut there.
const HISTORY_LIMIT: usize = 300;
/// Poster widths: queue rows, and the dense log rows.
const QUEUE_POSTER_W: f32 = 28.0;
const LOG_POSTER_W: f32 = 20.0;
const QUEUE_MENU: &str = "history-queue-menu";
const LOG_MENU: &str = "history-log-menu";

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

/// A queued change: "Episode 17 → 19 · Completed" when AniList last confirmed episode 17.
fn describe_queued(p: &EntryPatch, base_progress: Option<u32>, fmt: ScoreFormat) -> String {
    match (base_progress, p.progress) {
        (Some(from), Some(to)) if from != to => {
            let rest = describe_patch(
                &EntryPatch {
                    progress: None,
                    ..p.clone()
                },
                fmt,
            );
            let episodes = format!("Episode {from} → {to}");
            if rest.is_empty() {
                episodes
            } else {
                format!("{episodes} · {rest}")
            }
        }
        _ => describe_patch(p, fmt),
    }
}

/// HIST-01 log groups, by how many local calendar days ago a change was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Period {
    Today,
    Yesterday,
    LastWeek,
    LastMonth,
    Last3Months,
    LastYear,
    Older,
}

impl Period {
    pub fn of(days_ago: i64) -> Self {
        match days_ago {
            i64::MIN..=0 => Period::Today,
            1 => Period::Yesterday,
            2..=7 => Period::LastWeek,
            8..=31 => Period::LastMonth,
            32..=92 => Period::Last3Months,
            93..=365 => Period::LastYear,
            _ => Period::Older,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Period::Today => "Today",
            Period::Yesterday => "Yesterday",
            Period::LastWeek => "Last week",
            Period::LastMonth => "Last month",
            Period::Last3Months => "Last 3 months",
            Period::LastYear => "Last year",
            Period::Older => "Older",
        }
    }
}

fn local_date(ts: i64, fallback: NaiveDate) -> NaiveDate {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|t| t.with_timezone(&Local).date_naive())
        .unwrap_or(fallback)
}

/// Clock time for today and yesterday, the date further back ("Sep 28", "Dec 12, 2025").
fn when_label(ts: i64, period: Period, today: NaiveDate) -> String {
    let Some(t) = chrono::DateTime::from_timestamp(ts, 0).map(|t| t.with_timezone(&Local)) else {
        return String::new();
    };
    match period {
        Period::Today | Period::Yesterday => t.format("%H:%M").to_string(),
        _ if t.year() == today.year() => t.format("%b %-d").to_string(),
        _ => t.format("%b %-d, %Y").to_string(),
    }
}

/// Width of the log's date column: "Sep 30, 2024" at the small size.
const LOG_WHEN_W: f32 = 84.0;

/// What a history row means to the run merging: its anime, its period, and the episode it set
/// if setting that episode is all it did.
#[derive(Clone, Copy)]
struct EpisodeStep {
    anime: u32,
    period: Period,
    episode: Option<u32>,
}

/// The change text says nothing beyond the episode (or nothing at all).
fn only_progress(text: &str, episode: Option<u32>) -> bool {
    text.is_empty() || episode.is_some_and(|e| text == format!("Episode {e}"))
}

/// Rows of the newest-first log as runs: watching episodes 24, 25 and 26 of one show is one
/// line, not three. Only unbroken episode steps within a period join; every other row stands
/// alone.
fn episode_runs(steps: &[EpisodeStep]) -> Vec<std::ops::Range<usize>> {
    let mut runs: Vec<std::ops::Range<usize>> = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        let joins = i > 0 && {
            let prev = &steps[i - 1];
            prev.anime == step.anime
                && prev.period == step.period
                && matches!(
                    (prev.episode, step.episode),
                    (Some(newer), Some(older)) if older + 1 == newer
                )
        };
        match runs.last_mut() {
            Some(run) if joins => run.end = i + 1,
            _ => runs.push(i..i + 1),
        }
    }
    runs
}

/// The change text of an update row or merged run.
fn update_text(newest: &HistoryRow, run: &[HistoryRow], fmt: ScoreFormat) -> String {
    match (run.last().and_then(|h| h.episode), newest.episode) {
        (Some(oldest), Some(latest)) if run.len() > 1 => {
            format!("Episodes {oldest}\u{2013}{latest}")
        }
        (_, Some(latest)) if describe_patch(&newest.details, fmt).is_empty() => {
            format!("Episode {latest}")
        }
        _ => describe_patch(&newest.details, fmt),
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Title and poster of an anime on a row.
struct Shown {
    title: SharedString,
    poster: Option<ImageSource>,
}

/// One "what changed" line: an optional tinted lead ("Added", "Remove from list") and the rest.
fn change_line(theme: &Theme, lead: Option<(&'static str, Hsla)>, rest: String) -> Div {
    let mut text = Vec::new();
    if let Some((label, color)) = lead {
        text.push(
            div()
                .flex_none()
                .text_color(color)
                .child(label)
                .into_any_element(),
        );
    }
    if !rest.is_empty() {
        text.push(div().min_w_0().truncate().child(rest).into_any_element());
    }
    div()
        .min_w_0()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.text_muted)
        .children(text)
}

/// Zero-height box whose left edge sits `menu_w` px left of its parent's right edge.
fn right_anchor(menu_w: f32) -> Div {
    div().absolute().top_0().right_0().w(px(menu_w))
}

/// Small rounded label at the end of a queue row: Waiting, Sending or Rejected.
fn pill(theme: &Theme, glyph: Option<Icon>, label: &'static str, color: Hsla) -> Div {
    div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .px(px(8.0))
        .py(px(1.0))
        .rounded_full()
        .bg(color.opacity(0.12))
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(color)
        .when_some(glyph, |el, g| {
            el.child(icon(g).size(px(11.0)).text_color(color))
        })
        .when(color == theme.text_muted, |el| el.bg(wash(0.06)))
        .child(label)
}

impl Shell {
    /// HIST-03 "Keep locally": keep the queued changes locally without sending them; refused
    /// while an update is in flight.
    pub(crate) fn merge_queue(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            match s.services.store.queue_merge() {
                Ok(Some(n)) => {
                    s.queue_len = 0;
                    s.reload_list();
                    s.flash(format!("{n} queued changes kept locally."), false);
                }
                Ok(None) => s.flash("Please wait until the current update is sent.", false),
                Err(e) => s.flash(format!("Could not keep the queue: {e}"), true),
            }
            cx.notify();
        });
    }

    /// HIST-02: delete a history log line: one row, or every row of a merged run together.
    fn remove_history_rows(&mut self, ids: &[i64], cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            if let Err(e) = s.services.store.history_remove(ids) {
                let what = if ids.len() > 1 { "entries" } else { "entry" };
                s.flash(format!("Could not remove the history {what}: {e}"), true);
            }
            s.refresh_log();
            s.data_version += 1;
            cx.notify();
        });
    }

    fn toggle_history_menu(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.select_open = if self.select_open == Some(key) {
            None
        } else {
            Some(key)
        };
        cx.notify();
    }

    pub(crate) fn history_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        // Anime that left the list still show their title and poster (#125: loaded once,
        // not on every render).
        let ids: Vec<AnimeId> = {
            let state = self.state.read(cx);
            state
                .queue
                .iter()
                .map(|q| q.anime_id)
                .chain(state.history.iter().take(HISTORY_LIMIT).map(|h| h.anime_id))
                .collect()
        };
        self.want_anime(ids, cx);
        // Read everything first: the rows below need `cx` for their click handlers.
        let state = self.state.read(cx);
        let fmt = state.score_format();
        let now = crate::state::AppState::now();
        let online = state.connectivity != Connectivity::Offline;
        let signed_in = matches!(state.auth, AuthState::LoggedIn);
        let pushing = match state.activity {
            Activity::Pushing { remaining } => Some(remaining),
            _ => None,
        };
        let queue = state.queue.clone();
        let history = state.history.clone();
        let mut animes: HashMap<AnimeId, (SharedString, Option<Anime>)> = HashMap::new();
        for id in queue
            .iter()
            .map(|q| q.anime_id)
            .chain(history.iter().take(HISTORY_LIMIT).map(|h| h.anime_id))
        {
            animes.entry(id).or_insert_with(|| match state.row(id) {
                Some(r) => (r.title.clone(), Some(r.anime.clone())),
                None => match state.anime(id) {
                    Some(a) => (state.title_of(a), Some(a.clone())),
                    None => (format!("#{}", id.0).into(), None),
                },
            });
        }
        let shown: HashMap<AnimeId, Shown> = animes
            .into_iter()
            .map(|(id, (title, anime))| {
                let poster = anime.and_then(|a| self.poster_of(&a, cx));
                (id, Shown { title, poster })
            })
            .collect();
        let blank = Shown {
            title: SharedString::default(),
            poster: None,
        };
        let shown_of = |id: AnimeId| shown.get(&id).unwrap_or(&blank);

        // HIST-03: no queue edits while an update is being sent.
        let busy = pushing.is_some() || queue.iter().any(|q| q.in_flight);
        // Offline errors are not the change's fault; only count refusals made while online.
        let rejected =
            |q: &seiton_store::QueueItem| online && !q.in_flight && q.last_error.is_some();
        let n_rejected = queue.iter().filter(|&q| rejected(q)).count();

        // ---- sync card -----------------------------------------------------------------------
        let n = queue.len();
        let (glyph, tint, title, subtitle): (Option<Icon>, Hsla, String, String) = if n == 0 {
            (
                Some(Icon::Check),
                theme.success,
                "Everything is on AniList".into(),
                "Nothing is waiting to be sent.".into(),
            )
        } else if busy {
            let left = pushing.unwrap_or(n).max(1);
            (
                None,
                theme.accent,
                format!("Sending {}…", plural(n, "change", "changes")),
                format!("{left} left. Keep using Seiton; the rest follow automatically."),
            )
        } else if !online {
            (
                Some(Icon::Offline),
                theme.text_muted,
                format!("{} waiting to sync", plural(n, "change", "changes")),
                "You're offline. They'll be sent when AniList is reachable again.".into(),
            )
        } else if !signed_in {
            (
                Some(Icon::Cloud),
                theme.text_muted,
                format!("{} waiting to sync", plural(n, "change", "changes")),
                "They're sent once you sign in to AniList.".into(),
            )
        } else if n_rejected > 0 {
            (
                Some(Icon::Cloud),
                theme.text_muted,
                format!("{} waiting to sync", plural(n, "change", "changes")),
                format!("AniList rejected {n_rejected} of them. The others are sent as usual."),
            )
        } else {
            (
                Some(Icon::Cloud),
                theme.text_muted,
                format!("{} waiting to sync", plural(n, "change", "changes")),
                "They're sent to AniList automatically.".into(),
            )
        };
        let state_icon = div()
            .flex_none()
            .size(px(34.0))
            .rounded(px(layout::PANEL_RADIUS))
            .flex()
            .items_center()
            .justify_center()
            .bg(if busy && n > 0 {
                theme.accent.opacity(0.14)
            } else {
                wash(0.06)
            })
            .map(|el| match glyph {
                Some(g) => el.child(icon(g).text_color(tint)),
                None => el.child(spinner("history-sending", 16.0, tint)),
            });
        let queue_menu_open = self.select_open == Some(QUEUE_MENU);
        let menu_item = |id: &'static str, glyph: Icon, label: &'static str, hint: &'static str| {
            menu_row(theme, false)
                .id(id)
                .items_start()
                .when(busy, |el| el.opacity(0.45))
                .child(
                    icon(glyph)
                        .size(px(14.0))
                        .mt(px(2.0))
                        .text_color(theme.text_faint),
                )
                .child(
                    div().flex().flex_col().child(label).child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .child(hint),
                    ),
                )
        };
        let queue_menu = popover_card(theme)
            .w(px(250.0))
            .child(
                menu_item(
                    "history-keep-locally",
                    Icon::Check,
                    "Keep locally",
                    "Apply to your list without sending",
                )
                .when(!busy, |el| {
                    el.on_click(cx.listener(|this, _, _, cx| {
                        this.select_open = None;
                        this.confirm = Some(Confirm::MergeQueue);
                        cx.notify();
                    }))
                }),
            )
            .child(menu_separator())
            .child(
                menu_item(
                    "history-clear-queue",
                    Icon::Close,
                    "Clear queue…",
                    if busy {
                        "Wait until the current update is sent"
                    } else {
                        "Throw away unsent changes"
                    },
                )
                .text_color(theme.danger)
                .when(!busy, |el| {
                    el.on_click(cx.listener(|this, _, _, cx| {
                        this.select_open = None;
                        this.confirm = Some(Confirm::ClearQueue);
                        cx.notify();
                    }))
                }),
            );
        let actions = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(
                btn_ghost(theme, "Sync now")
                    .text_color(theme.text)
                    .when(busy, |el| el.opacity(0.45))
                    .id("sync-now")
                    .when(!busy, |el| {
                        el.on_click(cx.listener(|this, _, _, cx| {
                            this.state.read(cx).services.sync.synchronize();
                        }))
                    }),
            )
            .when(n > 0, |el| {
                el.child(
                    div()
                        .relative()
                        .child(
                            icon_button(theme, Icon::More, true)
                                .size(px(28.0))
                                .id("history-queue-more")
                                .when(!queue_menu_open, |el| {
                                    el.tooltip(text_tooltip("More queue actions"))
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_history_menu(QUEUE_MENU, cx)
                                })),
                        )
                        .when(queue_menu_open, |el| {
                            // Right-align the menu under the trigger: `float` anchors at
                            // its parent's top-left, so that parent starts one menu width left
                            // of the trigger's right edge.
                            el.child(right_anchor(250.0).child(float(
                                "history-queue-float",
                                queue_menu,
                                32.0,
                                Shell::dismiss_select(cx),
                            )))
                        }),
                )
            });
        let head = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(14.0))
            .px(px(20.0))
            .py(px(18.0))
            .child(state_icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_TITLE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_muted)
                            .child(subtitle),
                    ),
            )
            .child(actions);

        let queue_rows: Vec<_> = queue
            .iter()
            .map(|q| {
                let anime_id = q.anime_id;
                let s = shown_of(anime_id);
                let failed = rejected(q);
                let (lead, rest) = match q.action {
                    QueueAction::Delete => {
                        (Some(("Remove from list", theme.danger)), String::new())
                    }
                    QueueAction::Add => (
                        Some(("Add to list", theme.success)),
                        describe_queued(&q.patch, q.base_progress, fmt),
                    ),
                    QueueAction::Update => (None, describe_queued(&q.patch, q.base_progress, fmt)),
                };
                let status = if q.in_flight {
                    pill(theme, None, "Sending", theme.accent).child(spinner(
                        ("history-q-spin", q.id as usize),
                        11.0,
                        theme.accent,
                    ))
                } else if failed {
                    pill(theme, Some(Icon::Warning), "Rejected", theme.warning)
                } else {
                    pill(theme, Some(Icon::History), "Waiting", theme.text_muted)
                };
                let when = if q.in_flight {
                    "now".to_string()
                } else {
                    seiton_core::format::format_relative_time(q.updated_at, now, "")
                };
                div()
                    .id(("history-q", q.id as usize))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(14.0))
                    .px(px(20.0))
                    .py(px(10.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .when(failed, |el| el.bg(theme.warning.opacity(0.08)))
                    .when(!failed, |el| el.hover(|s| s.bg(wash(0.03))))
                    .child(poster(
                        theme,
                        ("history-q-poster", q.id as usize),
                        s.poster.clone(),
                        QUEUE_POSTER_W,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .id(("history-q-title", q.id as usize))
                                    .truncate()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .cursor_pointer()
                                    .hover(|s| s.opacity(0.8))
                                    .child(s.title.clone())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_details(anime_id, cx)
                                    })),
                            )
                            .child(change_line(theme, lead, rest))
                            .when_some(q.last_error.clone().filter(|_| failed), |el, e| {
                                el.child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .text_size(ui_size(layout::TEXT_SMALL))
                                        .text_color(theme.warning)
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .child(format!("AniList: {e}")),
                                        )
                                        .child(
                                            btn_ghost(theme, "Retry")
                                                .px(px(6.0))
                                                .py(px(1.0))
                                                .text_color(theme.text)
                                                .id(("history-q-retry", q.id as usize))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.state
                                                        .read(cx)
                                                        .services
                                                        .sync
                                                        .retry_now(anime_id);
                                                    cx.notify();
                                                })),
                                        ),
                                )
                            }),
                    )
                    .child(status)
                    .child(
                        div()
                            .flex_none()
                            .min_w(px(56.0))
                            .flex()
                            .justify_end()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .child(when),
                    )
            })
            .collect();
        let sync_card = div()
            .flex()
            .flex_col()
            .rounded(px(layout::CARD_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .overflow_hidden()
            .child(head)
            .children(queue_rows);

        // ---- history log ---------------------------------------------------------------------
        let today = Local::now().date_naive();
        let pending_remove = self.pages.history_remove;
        let mut groups: Vec<(Period, Vec<gpui::Stateful<Div>>)> = Vec::new();
        let shown_rows = &history[..history.len().min(HISTORY_LIMIT)];
        let steps: Vec<EpisodeStep> = shown_rows
            .iter()
            .map(|h| EpisodeStep {
                anime: h.anime_id.0,
                period: Period::of((today - local_date(h.time, today)).num_days()),
                episode: (h.kind == HistoryKind::Update
                    && only_progress(&describe_patch(&h.details, fmt), h.episode))
                .then_some(h.episode)
                .flatten(),
            })
            .collect();
        for run in episode_runs(&steps) {
            let h = &shown_rows[run.start];
            let hid = h.id;
            let ids: Vec<i64> = shown_rows[run.clone()].iter().map(|h| h.id).collect();
            let anime_id = h.anime_id;
            let s = shown_of(anime_id);
            let period = steps[run.start].period;
            let (lead, rest) = match h.kind {
                HistoryKind::Add => (
                    Some(("Added", theme.success)),
                    describe_patch(&h.details, fmt),
                ),
                HistoryKind::Remove => (Some(("Removed from list", theme.danger)), String::new()),
                HistoryKind::Update => (None, update_text(h, &shown_rows[run.clone()], fmt)),
            };
            // HIST-02: each log row can be removed, behind an inline confirmation.
            let remove = if pending_remove == Some(hid) {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_muted)
                            .child(if ids.len() > 1 {
                                "Remove these entries?"
                            } else {
                                "Remove this entry?"
                            }),
                    )
                    .child(
                        btn_ghost(theme, "Remove")
                            .text_color(theme.danger)
                            .py(px(2.0))
                            .id(("hist-remove-yes", hid as usize))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pages.history_remove = None;
                                this.remove_history_rows(&ids, cx);
                            })),
                    )
                    .child(
                        btn_ghost(theme, "Cancel")
                            .py(px(2.0))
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
            let row = div()
                .id(("history-h", hid as usize))
                .group("history-line")
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .px(px(2.0))
                .py(px(4.0))
                .min_h(px(38.0))
                .border_t_1()
                .border_color(hairline(0.05))
                .hover(|s| s.bg(wash(0.03)))
                // The date first: the log reads down this column, like a journal.
                .child(
                    div()
                        .flex_none()
                        .w(px(LOG_WHEN_W))
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_faint)
                        .child(when_label(h.time, period, today)),
                )
                .child(poster(
                    theme,
                    ("history-h-poster", hid as usize),
                    s.poster.clone(),
                    LOG_POSTER_W,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(
                            div()
                                .id(("history-h-title", hid as usize))
                                .flex_none()
                                .max_w(gpui::relative(0.6))
                                .truncate()
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.8))
                                .child(s.title.clone())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_details(anime_id, cx)
                                })),
                        )
                        .child(change_line(theme, lead, rest).flex_1()),
                )
                .child(remove);
            // `history_list` is newest first, so periods arrive in order.
            match groups.last_mut() {
                Some((p, rows)) if *p == period => rows.push(row),
                Some(_) | None => groups.push((period, vec![row])),
            }
        }
        let has_history = !groups.is_empty();
        let log_menu_open = self.select_open == Some(LOG_MENU);
        let log_head = div()
            .flex()
            .flex_row()
            .items_center()
            .child(section_title(theme, "Log"))
            .child(div().flex_1())
            .when(has_history, |el| {
                let menu = popover_card(theme).w(px(230.0)).child(
                    menu_row(theme, false)
                        .id("clear-history")
                        .text_color(theme.danger)
                        .child(icon(Icon::Trash).size(px(14.0)).text_color(theme.danger))
                        .child("Clear history…")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.select_open = None;
                            this.confirm = Some(Confirm::ClearHistory);
                            cx.notify();
                        })),
                );
                el.child(
                    div()
                        .relative()
                        .child(
                            icon_button(theme, Icon::More, true)
                                .size(px(28.0))
                                .id("history-log-more")
                                .when(!log_menu_open, |el| el.tooltip(text_tooltip("More")))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_history_menu(LOG_MENU, cx)
                                })),
                        )
                        .when(log_menu_open, |el| {
                            // Right-align the menu under the trigger: `float` anchors at
                            // its parent's top-left, so that parent starts one menu width left
                            // of the trigger's right edge.
                            el.child(right_anchor(230.0).child(float(
                                "history-log-float",
                                menu,
                                32.0,
                                Shell::dismiss_select(cx),
                            )))
                        }),
                )
            });
        let log = if has_history {
            div()
                .flex()
                .flex_col()
                .gap(px(20.0))
                .children(groups.into_iter().map(|(period, rows)| {
                    let count = rows.len();
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .text_size(ui_size(layout::TEXT_SMALL))
                                .child(
                                    div()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(theme.text_muted)
                                        .child(period.label()),
                                )
                                .child(div().text_color(theme.text_faint).child(count.to_string())),
                        )
                        .child(div().flex().flex_col().children(rows))
                }))
                .when(history.len() >= HISTORY_LIMIT, |el| {
                    el.child(
                        div()
                            .flex()
                            .justify_center()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .child(format!("Showing the latest {HISTORY_LIMIT} changes.")),
                    )
                })
        } else {
            empty_state(theme, Icon::History, "No history yet", "")
        };

        div()
            .flex()
            .flex_col()
            .gap(px(32.0))
            .pt(px(4.0))
            .child(sync_card)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(log_head)
                    .child(log),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periods_follow_calendar_days() {
        assert_eq!(Period::of(-1), Period::Today);
        assert_eq!(Period::of(0), Period::Today);
        assert_eq!(Period::of(1), Period::Yesterday);
        assert_eq!(Period::of(2), Period::LastWeek);
        assert_eq!(Period::of(7), Period::LastWeek);
        assert_eq!(Period::of(8), Period::LastMonth);
        assert_eq!(Period::of(31), Period::LastMonth);
        assert_eq!(Period::of(32), Period::Last3Months);
        assert_eq!(Period::of(92), Period::Last3Months);
        assert_eq!(Period::of(93), Period::LastYear);
        assert_eq!(Period::of(365), Period::LastYear);
        assert_eq!(Period::of(366), Period::Older);
    }

    #[test]
    fn watching_in_a_row_merges_into_one_line() {
        let step = |anime, episode| EpisodeStep {
            anime,
            period: Period::Today,
            episode,
        };
        // Newest first: 26, 25, 24 of one show, then a score edit, then another show.
        let steps = [
            step(1, Some(26)),
            step(1, Some(25)),
            step(1, Some(24)),
            step(1, None),
            step(2, Some(9)),
            step(2, Some(7)),
        ];
        assert_eq!(episode_runs(&steps), vec![0..3, 3..4, 4..5, 5..6]);
    }

    #[test]
    fn a_new_period_starts_a_new_run() {
        let at = |period, episode| EpisodeStep {
            anime: 1,
            period,
            episode: Some(episode),
        };
        let steps = [at(Period::Today, 5), at(Period::Yesterday, 4)];
        assert_eq!(episode_runs(&steps), vec![0..1, 1..2]);
    }

    #[test]
    fn queued_progress_shows_the_confirmed_episode() {
        let fmt = ScoreFormat::default();
        let p = EntryPatch {
            progress: Some(19),
            ..Default::default()
        };
        assert_eq!(describe_queued(&p, Some(17), fmt), "Episode 17 → 19");
        assert_eq!(describe_queued(&p, None, fmt), "Episode 19");
        assert_eq!(describe_queued(&p, Some(19), fmt), "Episode 19");
    }
}
