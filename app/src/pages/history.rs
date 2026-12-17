//! History page (HIST-01/02/03): a sync card with the changes still waiting for AniList, then
//! the history log grouped by period, with clear actions behind confirmations.
//!
//! Being offline is a normal state: queued changes show as a grey "Waiting". Only a change
//! AniList refused while we were online is drawn as Rejected, in the warning colour.
//!
//! The page is its own view (#299): it asks the [`Shell`] for app-wide things (the anime page,
//! the confirmation dialogs, off-list anime) through [`HistoryEvent`]s.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{Datelike as _, Local, NaiveDate};
use gpui::{
    App, Context, Div, Entity, EventEmitter, Hsla, ImageSource, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use seiton_core::{Anime, AnimeId, EntryPatch, ScoreFormat};
use seiton_store::{HistoryKind, HistoryRow, QueueAction, QueueItem};
use seiton_sync::{Activity, AuthState, Connectivity};
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::loader::spinner;
use seiton_ui::menu::{float, menu_row, menu_separator, popover_card};
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, hairline, layout, wash};
use seiton_ui::typography::ui_size;

use super::{empty_state, scrolled_page, section_title};
use crate::nav::Page;
use crate::posters::poster_for;
use crate::shell::{Confirm, Shell};
use crate::state::AppState;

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
        parts.push(if d.is_empty() {
            "Start date cleared".into()
        } else {
            format!("Started {}", d.display(""))
        });
    }
    if let Some(d) = p.completed_at {
        parts.push(if d.is_empty() {
            "Completion date cleared".into()
        } else {
            format!("Completed {}", d.display(""))
        });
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
#[derive(Clone, Default)]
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

/// What the History page asks of the [`Shell`] (#299). Emitted rather than called, so the
/// page never updates the Shell while the Shell is updating it.
#[derive(Clone, Debug)]
pub enum HistoryEvent {
    /// Open the anime page.
    OpenDetails(AnimeId),
    /// Ask before clearing the queue or the log, or keeping the queue locally. The dialog is
    /// the Shell's.
    Confirm(Confirm),
    /// Read these off-list anime into `AppState` (#125).
    WantAnime(Vec<AnimeId>),
}

/// The History page as its own view (#299, like Torrents in #126).
pub struct HistoryPage {
    state: Entity<AppState>,
    /// The Shell's page scroll, shared so its Back/Forward scroll restore (UX.md N3) covers
    /// this page.
    scroll: ScrollHandle,
    /// Which menu is open ([`QUEUE_MENU`], [`LOG_MENU`]), if any.
    select_open: Option<&'static str>,
    /// HIST-02: row whose inline "Remove?" confirmation is showing.
    pending_remove: Option<i64>,
}

impl EventEmitter<HistoryEvent> for HistoryPage {}

/// What one frame of the page shows, read from the state before any element is built.
struct Snapshot {
    queue: Arc<Vec<QueueItem>>,
    history: Arc<Vec<HistoryRow>>,
    animes: HashMap<AnimeId, Shown>,
    fmt: ScoreFormat,
    now: i64,
    online: bool,
    signed_in: bool,
    /// Changes left in the push that is running.
    pushing: Option<usize>,
}

impl Snapshot {
    fn shown(&self, id: AnimeId) -> Shown {
        self.animes.get(&id).cloned().unwrap_or_default()
    }

    /// HIST-03: no queue edits while an update is being sent.
    fn busy(&self) -> bool {
        self.pushing.is_some() || self.queue.iter().any(|q| q.in_flight)
    }

    /// Offline errors are not the change's fault; only count refusals made while online.
    fn rejected(&self, q: &QueueItem) -> bool {
        self.online && !q.in_flight && q.last_error.is_some()
    }
}

/// The sync card's head: icon (none while sending, a spinner shows then), its tint, title and
/// subtitle.
fn sync_state(theme: &Theme, s: &Snapshot) -> (Option<Icon>, Hsla, String, String) {
    let n = s.queue.len();
    let n_rejected = s.queue.iter().filter(|q| s.rejected(q)).count();
    let waiting = || format!("{} waiting to sync", plural(n, "change", "changes"));
    if !s.signed_in && n == 0 {
        (
            Some(Icon::Offline),
            theme.text_muted,
            "Not logged in".into(),
            "Log in to AniList to sync your list.".into(),
        )
    } else if n == 0 {
        (
            Some(Icon::Check),
            theme.success,
            "Synced with AniList".into(),
            String::new(),
        )
    } else if s.busy() {
        (
            None,
            theme.accent,
            format!("Sending {}…", plural(n, "change", "changes")),
            String::new(),
        )
    } else if !s.online {
        (
            Some(Icon::Offline),
            theme.text_muted,
            waiting(),
            "Offline — syncs when reconnected.".into(),
        )
    } else if !s.signed_in {
        (
            Some(Icon::Cloud),
            theme.text_muted,
            waiting(),
            "Log in to AniList to sync.".into(),
        )
    } else if n_rejected > 0 {
        (
            Some(Icon::Cloud),
            theme.text_muted,
            waiting(),
            format!(
                "{} rejected by AniList.",
                plural(n_rejected, "change", "changes")
            ),
        )
    } else {
        (
            Some(Icon::Cloud),
            theme.text_muted,
            waiting(),
            "Syncs automatically.".into(),
        )
    }
}

/// One entry of the queue menu: icon, label and what it does. Dimmed while `busy`.
fn queue_menu_item(
    theme: &Theme,
    id: &'static str,
    glyph: Icon,
    label: &'static str,
    hint: &'static str,
    busy: bool,
) -> Stateful<Div> {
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
}

/// The log's rows of one period under its name and count.
fn period_group(theme: &Theme, period: Period, rows: Vec<Stateful<Div>>) -> Div {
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
                .child(
                    div()
                        .text_color(theme.text_faint)
                        .child(rows.len().to_string()),
                ),
        )
        .child(div().flex().flex_col().children(rows))
}

impl HistoryPage {
    pub fn new(state: Entity<AppState>, scroll: ScrollHandle, cx: &mut Context<Self>) -> Self {
        // The queue, the log, the list and the sync state live in `AppState`.
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        Self {
            state,
            scroll,
            select_open: None,
            pending_remove: None,
        }
    }

    /// Esc, the palette or another page: close the open menu. True when one closed.
    pub(crate) fn close_select(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = self.select_open.take().is_some();
        if closed {
            cx.notify();
        }
        closed
    }

    /// Outside-press handler for a floated menu: closes whichever is open.
    fn dismiss_select(
        cx: &mut Context<Self>,
    ) -> impl Fn(&gpui::MouseDownEvent, &mut Window, &mut App) + 'static {
        cx.listener(|this, _, _, cx| {
            this.close_select(cx);
        })
    }

    fn toggle_menu(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.select_open = if self.select_open == Some(key) {
            None
        } else {
            Some(key)
        };
        cx.notify();
    }

    /// A menu entry that asks first: close the menu, open the Shell's dialog.
    fn ask(&mut self, confirm: Confirm, cx: &mut Context<Self>) {
        self.select_open = None;
        cx.emit(HistoryEvent::Confirm(confirm));
        cx.notify();
    }

    /// HIST-02: delete a history log line: one row, or every row of a merged run together.
    fn remove_rows(&mut self, ids: &[i64], cx: &mut Context<Self>) {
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

    /// Read everything first: the rows need `cx` for their click handlers.
    fn snapshot(&mut self, cx: &mut Context<Self>) -> Snapshot {
        let state = self.state.read(cx);
        let queue = state.queue.clone();
        let history = state.history.clone();
        let ids: Vec<AnimeId> = queue
            .iter()
            .map(|q| q.anime_id)
            .chain(history.iter().take(HISTORY_LIMIT).map(|h| h.anime_id))
            .collect();
        // Anime that left the list still show their title and poster (#125: loaded once,
        // not on every render).
        let missing = state.unknown_anime(ids.iter().copied());
        let mut animes: HashMap<AnimeId, (SharedString, Option<Anime>)> = HashMap::new();
        for id in ids {
            animes.entry(id).or_insert_with(|| match state.row(id) {
                Some(r) => (r.title.clone(), Some(r.anime.clone())),
                None => match state.anime(id) {
                    Some(a) => (state.title_of(a), Some(a.clone())),
                    None => (format!("#{}", id.0).into(), None),
                },
            });
        }
        let fmt = state.score_format();
        let online = state.connectivity != Connectivity::Offline;
        let signed_in = matches!(state.auth, AuthState::LoggedIn);
        let pushing = match state.activity {
            Activity::Pushing { remaining } => Some(remaining),
            _ => None,
        };
        if !missing.is_empty() {
            cx.emit(HistoryEvent::WantAnime(missing));
        }
        let animes = animes
            .into_iter()
            .map(|(id, (title, anime))| {
                let poster = anime.and_then(|a| poster_for(&self.state, &a, cx));
                (id, Shown { title, poster })
            })
            .collect();
        Snapshot {
            queue,
            history,
            animes,
            fmt,
            now: AppState::now(),
            online,
            signed_in,
            pushing,
        }
    }

    /// Everything under the page title: the sync card, then the log.
    fn body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let s = self.snapshot(cx);
        let groups = self.log_groups(theme, &s, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(32.0))
            .pt(px(4.0))
            .child(self.sync_card(theme, &s, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(self.log_head(theme, !groups.is_empty(), cx))
                    .child(Self::log(theme, groups, s.history.len())),
            )
    }

    // ---- sync card ---------------------------------------------------------------------------

    /// HIST-03: the sync state with its actions, then one row per queued change.
    fn sync_card(&self, theme: &Theme, s: &Snapshot, cx: &mut Context<Self>) -> Div {
        let rows: Vec<_> = s
            .queue
            .iter()
            .map(|q| self.queue_row(theme, s, q, cx))
            .collect();
        div()
            .flex()
            .flex_col()
            .rounded(px(layout::CARD_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .overflow_hidden()
            .child(self.sync_head(theme, s, cx))
            .children(rows)
    }

    fn sync_head(&self, theme: &Theme, s: &Snapshot, cx: &mut Context<Self>) -> Div {
        let (glyph, tint, title, subtitle) = sync_state(theme, s);
        let state_icon = div()
            .flex_none()
            .size(px(34.0))
            .rounded(px(layout::PANEL_RADIUS))
            .flex()
            .items_center()
            .justify_center()
            .bg(if s.busy() && !s.queue.is_empty() {
                theme.accent.opacity(0.14)
            } else {
                wash(0.06)
            })
            .map(|el| match glyph {
                Some(g) => el.child(icon(g).text_color(tint)),
                None => el.child(spinner("history-sending", 16.0, tint)),
            });
        div()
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
                    .when(!subtitle.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(ui_size(layout::TEXT_SMALL))
                                .text_color(theme.text_muted)
                                .child(subtitle),
                        )
                    }),
            )
            .child(self.queue_actions(theme, s, cx))
    }

    /// "Sync now", and the menu with the queue's other actions while something is queued.
    fn queue_actions(&self, theme: &Theme, s: &Snapshot, cx: &mut Context<Self>) -> Div {
        let busy = s.busy();
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .when(s.signed_in, |el| {
                el.child(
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
            })
            .when(!s.queue.is_empty(), |el| {
                el.child(self.more_menu(
                    theme,
                    QUEUE_MENU,
                    "history-queue-more",
                    "More queue actions",
                    "history-queue-float",
                    250.0,
                    |cx| Self::queue_menu(theme, busy, cx),
                    cx,
                ))
            })
    }

    fn queue_menu(theme: &Theme, busy: bool, cx: &mut Context<Self>) -> Div {
        popover_card(theme)
            .child(
                queue_menu_item(
                    theme,
                    "history-keep-locally",
                    Icon::Check,
                    "Keep locally",
                    "Apply to your list without sending",
                    busy,
                )
                .when(!busy, |el| {
                    el.on_click(cx.listener(|this, _, _, cx| this.ask(Confirm::MergeQueue, cx)))
                }),
            )
            .child(menu_separator())
            .child(
                queue_menu_item(
                    theme,
                    "history-clear-queue",
                    Icon::Close,
                    "Clear queue…",
                    if busy {
                        "Wait until the current update is sent"
                    } else {
                        "Throw away unsent changes"
                    },
                    busy,
                )
                .text_color(theme.danger)
                .when(!busy, |el| {
                    el.on_click(cx.listener(|this, _, _, cx| this.ask(Confirm::ClearQueue, cx)))
                }),
            )
    }

    /// A "..." button with the menu `key` floating under it while that is open, `width` wide.
    #[allow(clippy::too_many_arguments)]
    fn more_menu(
        &self,
        theme: &Theme,
        key: &'static str,
        button: &'static str,
        tip: &'static str,
        float_id: &'static str,
        width: f32,
        menu: impl FnOnce(&mut Context<Self>) -> Div,
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.select_open == Some(key);
        div()
            .relative()
            .child(
                icon_button(theme, Icon::More, true)
                    .size(px(28.0))
                    .id(button)
                    .when(!open, |el| el.tooltip(text_tooltip(tip)))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_menu(key, cx))),
            )
            .when(open, |el| {
                // Right-align the menu under the trigger: `float` anchors at its parent's
                // top-left, so that parent starts one menu width left of the trigger's right
                // edge.
                el.child(right_anchor(width).child(float(
                    float_id,
                    menu(cx).w(px(width)),
                    32.0,
                    Self::dismiss_select(cx),
                )))
            })
    }

    /// One queued change: the anime, what changes, and how its sending stands.
    fn queue_row(
        &self,
        theme: &Theme,
        s: &Snapshot,
        q: &QueueItem,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let anime_id = q.anime_id;
        let shown = s.shown(anime_id);
        let failed = s.rejected(q);
        let queued = || describe_queued(&q.patch, q.base_progress, s.fmt);
        let (lead, rest) = match q.action {
            QueueAction::Delete => (Some(("Remove from list", theme.danger)), String::new()),
            QueueAction::Add => (Some(("Add to list", theme.success)), queued()),
            QueueAction::Update => (None, queued()),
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
            seiton_core::format::format_relative_time(q.updated_at, s.now, "")
        };
        let error = q.last_error.clone().filter(|_| failed);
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
                shown.poster,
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
                            .child(shown.title)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(HistoryEvent::OpenDetails(anime_id))
                            })),
                    )
                    .child(change_line(theme, lead, rest))
                    .when_some(error, |el, e| {
                        el.child(Self::queue_error(theme, q.id, anime_id, e, cx))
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
    }

    /// Why AniList refused the change, and "Retry".
    fn queue_error(
        theme: &Theme,
        row: i64,
        anime_id: AnimeId,
        error: String,
        cx: &mut Context<Self>,
    ) -> Div {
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
                    .child(format!("AniList: {error}")),
            )
            .child(
                btn_ghost(theme, "Retry")
                    .px(px(6.0))
                    .py(px(1.0))
                    .text_color(theme.text)
                    .id(("history-q-retry", row as usize))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.read(cx).services.sync.retry_now(anime_id);
                        cx.notify();
                    })),
            )
    }

    // ---- history log -------------------------------------------------------------------------

    /// HIST-01: the log's rows by period, newest first, merged episode runs as one row.
    fn log_groups(
        &self,
        theme: &Theme,
        s: &Snapshot,
        cx: &mut Context<Self>,
    ) -> Vec<(Period, Vec<Stateful<Div>>)> {
        let today = Local::now().date_naive();
        let rows = &s.history[..s.history.len().min(HISTORY_LIMIT)];
        let steps: Vec<EpisodeStep> = rows
            .iter()
            .map(|h| EpisodeStep {
                anime: h.anime_id.0,
                period: Period::of((today - local_date(h.time, today)).num_days()),
                episode: (h.kind == HistoryKind::Update
                    && only_progress(&describe_patch(&h.details, s.fmt), h.episode))
                .then_some(h.episode)
                .flatten(),
            })
            .collect();
        let mut groups: Vec<(Period, Vec<Stateful<Div>>)> = Vec::new();
        for run in episode_runs(&steps) {
            let period = steps[run.start].period;
            let row = self.log_row(theme, s, &rows[run], period, today, cx);
            // `history_list` is newest first, so periods arrive in order.
            match groups.last_mut() {
                Some((p, rows)) if *p == period => rows.push(row),
                Some(_) | None => groups.push((period, vec![row])),
            }
        }
        groups
    }

    /// One log line for `run` (never empty): its date, the anime and what changed.
    fn log_row(
        &self,
        theme: &Theme,
        s: &Snapshot,
        run: &[HistoryRow],
        period: Period,
        today: NaiveDate,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let h = &run[0];
        let hid = h.id;
        let anime_id = h.anime_id;
        let shown = s.shown(anime_id);
        let (lead, rest) = match h.kind {
            HistoryKind::Add => (
                Some(("Added", theme.success)),
                describe_patch(&h.details, s.fmt),
            ),
            HistoryKind::Remove => (Some(("Removed from list", theme.danger)), String::new()),
            HistoryKind::Update => (None, update_text(h, run, s.fmt)),
        };
        div()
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
                shown.poster,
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
                            .child(shown.title)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(HistoryEvent::OpenDetails(anime_id))
                            })),
                    )
                    .child(change_line(theme, lead, rest).flex_1()),
            )
            .child(self.remove_control(theme, run, cx))
    }

    /// HIST-02: each log row can be removed, behind an inline confirmation.
    fn remove_control(&self, theme: &Theme, run: &[HistoryRow], cx: &mut Context<Self>) -> Div {
        let hid = run[0].id;
        if self.pending_remove != Some(hid) {
            return div()
                .opacity(0.0)
                .group_hover("history-line", |s| s.opacity(1.0))
                .child(
                    icon_button(theme, Icon::Trash, true)
                        .id(("hist-remove", hid as usize))
                        .tooltip(text_tooltip("Remove from history"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pending_remove = Some(hid);
                            cx.notify();
                        })),
                );
        }
        let ids: Vec<i64> = run.iter().map(|h| h.id).collect();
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
                        this.pending_remove = None;
                        this.remove_rows(&ids, cx);
                    })),
            )
            .child(
                btn_ghost(theme, "Cancel")
                    .py(px(2.0))
                    .id(("hist-remove-no", hid as usize))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pending_remove = None;
                        cx.notify();
                    })),
            )
    }

    /// "Log" and, when there is one, its menu.
    fn log_head(&self, theme: &Theme, has_history: bool, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_row()
            .items_center()
            .child(section_title(theme, "Log"))
            .child(div().flex_1())
            .when(has_history, |el| {
                el.child(self.more_menu(
                    theme,
                    LOG_MENU,
                    "history-log-more",
                    "More",
                    "history-log-float",
                    230.0,
                    |cx| {
                        popover_card(theme).child(
                            menu_row(theme, false)
                                .id("clear-history")
                                .text_color(theme.danger)
                                .child(icon(Icon::Trash).size(px(14.0)).text_color(theme.danger))
                                .child("Clear history…")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ask(Confirm::ClearHistory, cx)
                                })),
                        )
                    },
                    cx,
                ))
            })
    }

    /// The groups of the log, of `total` rows in the history.
    fn log(theme: &Theme, groups: Vec<(Period, Vec<Stateful<Div>>)>, total: usize) -> Div {
        if groups.is_empty() {
            return empty_state(theme, Icon::History, "No history yet", "");
        }
        div()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .children(
                groups
                    .into_iter()
                    .map(|(period, rows)| period_group(theme, period, rows)),
            )
            .when(total > HISTORY_LIMIT, |el| {
                el.child(
                    div()
                        .flex()
                        .justify_center()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_faint)
                        .child(format!("Showing latest {HISTORY_LIMIT} changes")),
                )
            })
    }
}

impl Render for HistoryPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let body = self.body(&theme, cx);
        scrolled_page(&theme, Page::History.title(), &self.scroll, body)
    }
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
                    s.flash(
                        format!("Kept {} locally", plural(n, "change", "changes")),
                        false,
                    );
                }
                Ok(None) => s.flash("Please wait until the current update is sent.", false),
                Err(e) => s.flash(format!("Could not keep changes locally: {e}"), true),
            }
            cx.notify();
        });
    }

    /// Requests from the History page (#299).
    pub(crate) fn on_history_event(&mut self, ev: &HistoryEvent, cx: &mut Context<Self>) {
        match ev {
            HistoryEvent::OpenDetails(id) => self.open_details(*id, cx),
            HistoryEvent::Confirm(confirm) => {
                self.confirm = Some(confirm.clone());
                cx.notify();
            }
            // Not a redraw: the page draws again when `AppState` has them.
            HistoryEvent::WantAnime(ids) => self.want_anime(ids.iter().copied(), cx),
        }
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
