//! Anime List page (LIST-01..17): a header with the group tabs and sync state, one toolbar,
//! then per-group table or cards with sorting, fuzzy find, inline progress/score edits,
//! context menu, column reorder/resize, multi-selection with a batch bar, and tooltips. Both
//! views are virtualized.

use seiton_ui::typography::ui_size;
use std::sync::Arc;

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Div, DragMoveEvent, ElementId,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, uniform_list,
};
use seiton_core::format::{format_date_range, format_name, format_relative_time, format_season};
use seiton_core::{AnimeId, ListGroup};
use seiton_sync::Connectivity;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::fuzzy::fuzzy_match;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{float, menu_heading, menu_list, menu_separator, popover_card, select_row};
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, hairline, layout, wash};

use super::columns::{self, Column, ColumnLayout};
use super::empty_state;
use super::list_actions::{BatchInput, MenuSub};
use crate::nav::Page;
use crate::shell::{ContextMenu, Shell};
use crate::state::{AppState, ListView, Row};

/// Page margin left and right of the header, toolbar and cards.
const PAGE_X: f32 = 36.0;
/// Table rows: a 30 px cover, the title and a second line.
const ROW_H: f32 = 60.0;
/// Row padding: the checkbox column sits a little left of the page margin.
const ROW_PL: f32 = 30.0;
const ROW_GAP: f32 = 24.0;
const THUMB_W: f32 = 30.0;
const CHECK_W: f32 = 28.0;
const CARD_W: f32 = 160.0;
const CARD_GAP: f32 = 26.0;
const CARD_ROW_GAP: f32 = 32.0;
/// Card height: poster (1.5 x width) + two title lines + caption + gaps.
const CARD_ROW_H: f32 = CARD_W * 1.5 + 7.0 + 34.0 + 4.0 + 17.0 + CARD_ROW_GAP;

/// Sort columns (LIST-03). Persisted as `id()` in the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Title,
    Progress,
    Duration,
    Rewatches,
    Score,
    Average,
    Type,
    Season,
    Started,
    Completed,
    Updated,
    Notes,
}

impl SortKey {
    pub const ALL: [SortKey; 12] = [
        SortKey::Title,
        SortKey::Progress,
        SortKey::Duration,
        SortKey::Rewatches,
        SortKey::Score,
        SortKey::Average,
        SortKey::Type,
        SortKey::Season,
        SortKey::Started,
        SortKey::Completed,
        SortKey::Updated,
        SortKey::Notes,
    ];

    pub fn id(self) -> &'static str {
        match self {
            SortKey::Title => "title",
            SortKey::Progress => "progress",
            SortKey::Duration => "duration",
            SortKey::Rewatches => "rewatches",
            SortKey::Score => "score",
            SortKey::Average => "average",
            SortKey::Type => "type",
            SortKey::Season => "season",
            SortKey::Started => "started",
            SortKey::Completed => "completed",
            SortKey::Updated => "updated",
            SortKey::Notes => "notes",
        }
    }

    pub fn from_id(s: &str) -> SortKey {
        Self::ALL
            .into_iter()
            .find(|k| k.id() == s)
            .unwrap_or(SortKey::Title)
    }

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Title => "Title",
            SortKey::Progress => "Progress",
            SortKey::Duration => "Duration",
            SortKey::Rewatches => "Rewatches",
            SortKey::Score => "Score",
            SortKey::Average => "Average",
            SortKey::Type => "Type",
            SortKey::Season => "Season",
            SortKey::Started => "Started",
            SortKey::Completed => "Completed",
            SortKey::Updated => "Last updated",
            SortKey::Notes => "Notes",
        }
    }

    /// Taiga's per-column default direction: text ascending, numbers/dates descending.
    pub fn default_ascending(self) -> bool {
        matches!(self, SortKey::Title | SortKey::Type | SortKey::Notes)
    }
}

/// Every table column (order, visibility, width) per the session (LIST-02).
pub fn column_layout(state: &AppState) -> Vec<ColumnLayout> {
    columns::resolve(&state.session.list.columns)
}

/// Visible columns with widths, in display order.
pub fn visible_columns(state: &AppState) -> Vec<(Column, f32)> {
    columns::visible(&column_layout(state))
}

/// Rows of `group`, fuzzy-filtered (LIST-08) on every title and synonym, sorted per the
/// session.
pub fn visible_rows(state: &AppState, group: ListGroup, filter: &str) -> Vec<Arc<Row>> {
    let key = SortKey::from_id(&state.session.list.sort_column);
    let asc = state.session.list.sort_ascending;
    let query = filter.trim();
    let mut rows: Vec<Arc<Row>> = state
        .rows_in(group)
        .filter(|r| query.is_empty() || fuzzy_hit(state, r, query))
        .cloned()
        .collect();
    let title = |r: &Row| r.title.to_lowercase();
    rows.sort_by(|a, b| {
        let ord = match key {
            SortKey::Title => title(a).cmp(&title(b)),
            SortKey::Progress => {
                let ratio = |r: &Row| {
                    seiton_core::anime::progress_ratio(r.entry.progress, r.anime.total_episodes())
                };
                ratio(a)
                    .total_cmp(&ratio(b))
                    .then(a.entry.progress.cmp(&b.entry.progress))
            }
            SortKey::Duration => a.anime.duration.cmp(&b.anime.duration),
            SortKey::Rewatches => a.entry.repeat.cmp(&b.entry.repeat),
            SortKey::Score => a.entry.score.cmp(&b.entry.score),
            SortKey::Average => a.anime.average_score.cmp(&b.anime.average_score),
            SortKey::Type => format_name(a.anime.format).cmp(format_name(b.anime.format)),
            SortKey::Season => a.anime.start_date.cmp(&b.anime.start_date),
            SortKey::Started => a.entry.started_at.cmp(&b.entry.started_at),
            SortKey::Completed => a.entry.completed_at.cmp(&b.entry.completed_at),
            SortKey::Updated => a.entry.updated_at.cmp(&b.entry.updated_at),
            SortKey::Notes => a
                .entry
                .notes
                .to_lowercase()
                .cmp(&b.entry.notes.to_lowercase()),
        };
        // Secondary: title ascending (v1).
        let ord = if asc { ord } else { ord.reverse() };
        ord.then_with(|| title(a).cmp(&title(b)))
    });
    super::list_library::float_available(state, &mut rows); // LIST-12
    rows
}

/// LIST-08: a fuzzy match on the shown title, the AniList titles, AniList's synonyms or the
/// user's own synonyms.
fn fuzzy_hit(state: &AppState, row: &Row, query: &str) -> bool {
    let t = &row.anime.titles;
    let user = state.user.get(&row.anime.id);
    [
        row.title.as_ref(),
        t.romaji.as_str(),
        t.english.as_str(),
        t.native.as_str(),
    ]
    .into_iter()
    .chain(row.anime.synonyms.iter().map(String::as_str))
    .chain(
        user.into_iter()
            .flat_map(|u| u.synonyms.iter().map(String::as_str)),
    )
    .any(|name| fuzzy_match(query, name).is_some())
}

/// A header being dragged to a new position (LIST-02).
#[derive(Clone)]
pub struct ColumnDrag {
    column: Column,
    label: SharedString,
}

/// A header edge being dragged to resize its column (LIST-02).
#[derive(Clone)]
pub struct ColumnResize {
    column: Column,
}

/// What follows the cursor while a header is dragged (nothing while resizing).
struct DragGhost(Option<SharedString>);

impl Render for DragGhost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx);
        match &self.0 {
            Some(label) => div()
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.float_bg())
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text)
                .child(label.clone()),
            None => div(),
        }
    }
}

/// Local date and time of a unix timestamp (LIST-17 tooltip).
fn absolute_time(t: i64) -> String {
    if t <= 0 {
        return "Never updated".into();
    }
    chrono::DateTime::from_timestamp(t, 0)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%-d %b %Y %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// Title tooltip (LIST-17): the full title, the other AniList titles and the notes.
fn title_tooltip(row: &Row) -> String {
    let mut lines = vec![row.title.to_string()];
    let t = &row.anime.titles;
    for alt in [&t.romaji, &t.english, &t.native] {
        if !alt.is_empty() && !lines.iter().any(|l| l == alt) {
            lines.push(alt.clone());
        }
    }
    if !row.entry.notes.trim().is_empty() {
        lines.push(format!("Notes: {}", row.entry.notes.trim()));
    }
    lines.join("\n")
}

/// A 15 px checkbox: `on` fills it with the accent and a check, `partial` with a dash.
fn checkbox(theme: &Theme, on: bool, partial: bool) -> Div {
    div()
        .size(px(15.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.0))
        .border_1()
        .cursor_pointer()
        .map(|el| {
            if on || partial {
                el.bg(theme.accent_strong)
                    .border_color(theme.accent_strong)
                    .child(
                        icon(if on { Icon::Check } else { Icon::Minus })
                            .size(px(11.0))
                            .text_color(theme.on_accent),
                    )
            } else {
                el.border_color(theme.border_strong)
            }
        })
}

/// Quiet toolbar button: muted text, hover wash; `open` keeps the wash while its menu shows.
fn tool_button(theme: &Theme, open: bool) -> Div {
    let text = theme.text;
    div()
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .px(px(9.0))
        .py(px(5.0))
        .rounded(px(7.0))
        .text_size(ui_size(layout::TEXT_SMALL))
        .cursor_pointer()
        .text_color(if open { text } else { theme.text_muted })
        .when(open, |el| el.bg(wash(0.06)))
        .hover(move |s| s.bg(wash(0.06)).text_color(text))
}

/// "Play N" pill (LIST-12): the next episode is in the library. The caller adds the click.
fn play_pill(theme: &Theme, next: u32) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .pl(px(4.0))
        .pr(px(9.0))
        .py(px(3.0))
        .rounded_full()
        .border_1()
        .border_color(theme.accent.opacity(0.45))
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.text)
        .cursor_pointer()
        .hover(|s| s.bg(theme.accent.opacity(0.14)))
        .child(
            div()
                .size(px(18.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.solid)
                .child(icon(Icon::Play).size(px(8.0)).text_color(theme.on_solid)),
        )
        .child(format!("Play {next}"))
}

/// What the header's sync line needs, read before `cx` is borrowed for listeners.
#[derive(Clone, Copy)]
struct SyncSummary {
    failed: usize,
    queued: usize,
    offline: bool,
    signed_in: bool,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl Shell {
    /// The whole Anime List page: header with the group tabs, toolbar, table or cards, and
    /// the batch bar while several entries are selected.
    pub(crate) fn list_page(
        &mut self,
        group: ListGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let state = self.state.read(cx);
        let view = state.list_view();
        let rows = visible_rows(state, group, &self.filter);
        let total = state.list_counts[group as usize];
        let ids: Vec<AnimeId> = rows.iter().map(|r| r.anime.id).collect();
        let selected = self.pages.list.selection.in_order(&ids);
        let shown = rows.len();

        let content: AnyElement = if total == 0 {
            empty_state(
                &theme,
                Icon::List,
                &format!("Nothing in {}", group.name()),
                "Entries with this status will appear here. Add anime from Search.",
            )
            .into_any_element()
        } else if rows.is_empty() {
            empty_state(
                &theme,
                Icon::Search,
                "No entries match",
                &format!(
                    "Nothing in {} matches \u{201c}{}\u{201d}. Press Enter to search AniList instead.",
                    group.name(),
                    self.filter.trim()
                ),
            )
            .into_any_element()
        } else if view == ListView::Table {
            self.table(&theme, rows, cx)
        } else {
            self.cards(&theme, rows, window, cx)
        };

        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .child(self.list_header(&theme, group, cx))
            .child(self.list_toolbar(&theme, view, shown, total, cx))
            .child(div().flex_1().min_h_0().child(content))
            .when(selected.len() > 1, |el| {
                el.child(self.selection_bar(&theme, selected, cx))
            })
            .into_any_element()
    }

    /// Title, entry count, sync state, then the group tabs (LIST-01).
    fn list_header(&mut self, theme: &Theme, group: ListGroup, cx: &mut Context<Self>) -> Div {
        let (counts, sync) = {
            let state = self.state.read(cx);
            (
                state.list_counts,
                SyncSummary {
                    failed: state.failed.len(),
                    queued: state.queue_len,
                    offline: state.connectivity == Connectivity::Offline,
                    signed_in: state.viewer.is_some(),
                },
            )
        };
        let n = counts[group as usize];
        let sync = Self::sync_status(theme, sync, cx);
        let mut tabs = div()
            .flex()
            .flex_row()
            .items_end()
            .gap(px(8.0))
            .border_b_1()
            .border_color(hairline(0.08));
        for g in ListGroup::ALL {
            let active = g == group;
            let text = theme.text;
            tabs = tabs.child(
                div()
                    .id(ElementId::from(SharedString::from(format!(
                        "list-tab-{}",
                        g.name()
                    ))))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .px(px(4.0))
                    .pt(px(8.0))
                    .pb(px(10.0))
                    .mb(px(-1.0))
                    .border_b_2()
                    .border_color(if active {
                        text
                    } else {
                        gpui::transparent_black()
                    })
                    .text_size(ui_size(layout::TEXT_BODY))
                    .cursor_pointer()
                    .text_color(if active { text } else { theme.text_muted })
                    .when(active, |el| el.font_weight(gpui::FontWeight::MEDIUM))
                    .hover(move |s| s.text_color(text))
                    .child(g.name())
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .child(counts[g as usize].to_string()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state
                            .update(cx, |s, cx| s.navigate(Page::AnimeList(g), cx));
                    })),
            );
        }
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .px(px(PAGE_X))
            .pt(px(32.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Anime list"),
                    )
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_BODY))
                            .text_color(theme.text_muted)
                            .child(plural(n, "entry", "entries")),
                    )
                    .child(div().flex_1())
                    .child(sync),
            )
            .child(tabs)
    }

    /// Header sync state: grey while changes wait (offline is normal), warning only when
    /// AniList rejected a change, with a link to History.
    fn sync_status(theme: &Theme, sync: SyncSummary, cx: &mut Context<Self>) -> AnyElement {
        let line = |glyph: Icon, color: gpui::Hsla, text: String| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(color)
                .child(icon(glyph).size(px(12.0)).text_color(color))
                .child(text)
        };
        let failed = sync.failed;
        if failed > 0 {
            let text = theme.text;
            return line(
                Icon::Warning,
                theme.warning,
                format!("{} not synced \u{b7}", plural(failed, "change", "changes")),
            )
            .child(
                div()
                    .id("list-sync-review")
                    .cursor_pointer()
                    .text_color(text)
                    .hover(|s| s.opacity(0.8))
                    .child("Review in History")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |s, cx| s.navigate(Page::History, cx));
                    })),
            )
            .into_any_element();
        }
        if sync.queued > 0 {
            let offline = if sync.offline { " \u{b7} offline" } else { "" };
            return line(
                Icon::Cloud,
                theme.text_muted,
                format!(
                    "{} waiting to sync{offline}",
                    plural(sync.queued, "change", "changes")
                ),
            )
            .into_any_element();
        }
        if sync.signed_in {
            return line(Icon::Check, theme.text_faint, "Synced".into()).into_any_element();
        }
        div().into_any_element()
    }

    /// Filter summary on the left; sort, columns, view and More on the right.
    fn list_toolbar(
        &mut self,
        theme: &Theme,
        view: ListView,
        shown: usize,
        total: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let query = self.search.read(cx).value().trim().to_string();
        let filter = (!query.is_empty()).then(|| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .pl(px(9.0))
                        .pr(px(4.0))
                        .py(px(3.0))
                        .rounded_full()
                        .bg(theme.accent.opacity(0.14))
                        .border_1()
                        .border_color(theme.accent.opacity(0.45))
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text)
                        .child(div().truncate().child(format!("\u{201c}{query}\u{201d}")))
                        .child(
                            seiton_ui::button::icon_button(theme, Icon::Close, true)
                                .size(px(16.0))
                                .rounded_full()
                                .id("list-filter-clear")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.clear_search_box(window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_muted)
                        .child(format!("{shown} of {total} match")),
                )
        });
        let view_button =
            |id: &'static str, glyph: Icon, on: bool, to: ListView, cx: &mut Context<Self>| {
                let text = theme.text;
                div()
                    .id(id)
                    .w(px(28.0))
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .text_color(if on { text } else { theme.text_faint })
                    .when(on, |el| el.bg(theme.surface_raised).shadow_sm())
                    .hover(move |s| s.text_color(text))
                    .child(icon(glyph).size(px(14.0)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |s, cx| s.set_list_view(to, cx))
                    }))
            };
        let views = div()
            .flex()
            .flex_row()
            .flex_none()
            .p(px(2.0))
            .rounded(px(8.0))
            .bg(wash(0.06))
            .child(view_button(
                "view-table",
                Icon::List,
                view == ListView::Table,
                ListView::Table,
                cx,
            ))
            .child(view_button(
                "view-cards",
                Icon::Grid,
                view == ListView::Cards,
                ListView::Cards,
                cx,
            ));
        let columns_open = self.pages.column_menu.is_some();
        let columns_button = (view == ListView::Table).then(|| {
            tool_button(theme, columns_open)
                .child(icon(Icon::Settings).size(px(13.0)))
                .child("Columns")
                // The header right-click menu, opened at the button (LIST-02).
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                        this.pages.list.column_target = None;
                        this.pages.column_menu = Some(ev.position);
                        cx.notify();
                    }),
                )
        });
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .px(px(PAGE_X))
            .pt(px(18.0))
            .pb(px(14.0))
            .child(div().flex_1().min_w_0().children(filter))
            .child(self.sort_select(theme, cx))
            .children(columns_button)
            .child(views)
            .child(div().w(px(1.0)).h(px(18.0)).bg(hairline(0.08)))
            .child(self.list_more_menu(theme, cx))
    }

    /// Sort button (LIST-03): the column and its direction; the menu also flips direction.
    fn sort_select(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let (key, asc) = {
            let l = &self.state.read(cx).session.list;
            (SortKey::from_id(&l.sort_column), l.sort_ascending)
        };
        let open = self.select_open == Some("sort");
        let chevron = if asc {
            Icon::ChevronUp
        } else {
            Icon::ChevronDown
        };
        div()
            .relative()
            .child(
                tool_button(theme, open)
                    .id("sort-trigger")
                    .child(
                        div()
                            .text_color(theme.text)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(key.label()),
                    )
                    .child(icon(chevron).size(px(12.0)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.select_open = if this.select_open == Some("sort") {
                            None
                        } else {
                            Some("sort")
                        };
                        cx.notify();
                    })),
            )
            .when(open, |el| {
                let card = popover_card(theme)
                    .w(px(200.0))
                    .child(menu_heading(theme, "Sort by"))
                    .children(SortKey::ALL.map(|k| {
                        select_row(theme, k.label(), k == key)
                            .id(ElementId::from(SharedString::from(format!(
                                "sort-{}",
                                k.id()
                            ))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_open = None;
                                if k != key {
                                    this.set_sort(k, cx);
                                } else {
                                    cx.notify();
                                }
                            }))
                    }))
                    .child(menu_separator())
                    .child(
                        seiton_ui::menu::menu_row(theme, false)
                            .id("sort-direction")
                            .child(
                                icon(if asc {
                                    Icon::ChevronDown
                                } else {
                                    Icon::ChevronUp
                                })
                                .size(px(14.0))
                                .text_color(theme.text_muted),
                            )
                            .child(if asc { "Descending" } else { "Ascending" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.select_open = None;
                                this.state.update(cx, |s, cx| {
                                    s.session.list.sort_ascending = !s.session.list.sort_ascending;
                                    s.save_session();
                                    cx.notify();
                                })
                            })),
                    );
                el.child(float("sort-menu", card, 34.0, Shell::dismiss_select(cx)))
            })
    }

    /// Floating batch bar (MEDIA-06) while two or more entries are selected: Status, Score
    /// and Episode open the batch edit menus at the button, More opens the batch menu.
    fn selection_bar(&mut self, theme: &Theme, ids: Vec<AnimeId>, cx: &mut Context<Self>) -> Div {
        let n = ids.len();
        let first = ids[0];
        let menu_button = |key: &'static str,
                           label: Option<&'static str>,
                           sub: Option<MenuSub>,
                           cx: &mut Context<Self>| {
            tool_button(theme, false)
                .id(key)
                .text_color(theme.text)
                .when_some(label, |el, l| {
                    el.child(l).child(
                        icon(Icon::ChevronDown)
                            .size(px(12.0))
                            .text_color(theme.text_faint),
                    )
                })
                .when(label.is_none(), |el| {
                    el.child(icon(Icon::More).size(px(14.0)).text_color(theme.text_muted))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.open_menu(
                            ContextMenu {
                                anime: first,
                                position: ev.position,
                            },
                            cx,
                        );
                        // `open_menu` resets the submenu; open straight into this one.
                        this.pages.list.menu_sub = sub;
                    }),
                )
        };
        let separator = || div().w(px(1.0)).h(px(18.0)).mx(px(4.0)).bg(hairline(0.10));
        let episode_ids = ids.clone();
        let bar = div()
            .id("list-selection-bar")
            .occlude()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .pl(px(14.0))
            .pr(px(6.0))
            .py(px(5.0))
            .rounded(px(12.0))
            .bg(theme.float_bg())
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .child(
                div()
                    .mr(px(8.0))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(format!("{n} selected")),
            )
            .child(menu_button(
                "batch-bar-status",
                Some("Status"),
                Some(MenuSub::BatchStatus),
                cx,
            ))
            .child(menu_button(
                "batch-bar-score",
                Some("Score"),
                Some(MenuSub::BatchScore),
                cx,
            ))
            .child(
                tool_button(theme, false)
                    .id("batch-bar-episode")
                    .text_color(theme.text)
                    .child("Episode...")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_batch_input(BatchInput::Episode, episode_ids.clone(), window, cx);
                    })),
            )
            .child(menu_button("batch-bar-more", None, None, cx))
            .child(separator())
            .child(
                tool_button(theme, false)
                    .id("batch-bar-clear")
                    .child(icon(Icon::Close).size(px(12.0)))
                    .child("Clear")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pages.list.selection.clear();
                        cx.notify();
                    })),
            );
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(18.0))
            .flex()
            .flex_row()
            .justify_center()
            .child(bar)
    }

    /// Header click / sort menu: same column toggles direction, a new one uses its default.
    fn set_sort(&mut self, key: SortKey, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            let l = &mut s.session.list;
            if l.sort_column == key.id() {
                l.sort_ascending = !l.sort_ascending;
            } else {
                l.sort_column = key.id().into();
                l.sort_ascending = key.default_ascending();
            }
            s.save_session();
            cx.notify();
        });
    }

    /// Change the column layout; `save` writes session.json (resizes save on drop).
    fn update_columns(
        &mut self,
        save: bool,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Vec<ColumnLayout>) -> bool,
    ) {
        self.state.update(cx, |s, cx| {
            let mut layout = columns::resolve(&s.session.list.columns);
            if f(&mut layout) {
                s.session.list.columns = columns::to_state(&layout);
                if save {
                    s.save_session();
                }
                cx.notify();
            }
        });
    }

    fn row_events(
        el: gpui::Stateful<Div>,
        id: AnimeId,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        el.on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
            let m = ev.modifiers();
            this.list_click(id, m.secondary(), m.shift, cx);
            if ev.click_count() >= 2 && !m.secondary() && !m.shift {
                // LIST-15: configurable double-click action.
                let action = this.state.read(cx).settings.list.double_click;
                this.run_list_action(action, id, cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                if !this.pages.list.selection.contains(id) {
                    this.pages.list.selection.set_single(id);
                }
                this.open_menu(
                    ContextMenu {
                        anime: id,
                        position: ev.position,
                    },
                    cx,
                );
            }),
        )
        .on_mouse_down(
            MouseButton::Middle,
            cx.listener(move |this, _, _, cx| {
                // LIST-09/15: configurable middle-click action (default: play next).
                let action = this.state.read(cx).settings.list.middle_click;
                this.run_list_action(action, id, cx);
            }),
        )
    }

    /// Whether a row is highlighted: in the multi-selection, or the single selected entry.
    fn row_selected(&self, id: AnimeId) -> bool {
        let sel = &self.pages.list.selection;
        sel.contains(id) || (sel.is_empty() && self.selected == Some(id))
    }

    fn table(&mut self, theme: &Theme, rows: Vec<Arc<Row>>, cx: &mut Context<Self>) -> AnyElement {
        let (key, asc) = {
            let l = &self.state.read(cx).session.list;
            (SortKey::from_id(&l.sort_column), l.sort_ascending)
        };
        let columns = visible_columns(self.state.read(cx));
        let (all, some) = {
            let sel = &self.pages.list.selection;
            let hits = rows.iter().filter(|r| sel.contains(r.anime.id)).count();
            (hits == rows.len(), hits > 0)
        };
        let select_all = div()
            .id("select-all")
            .w(px(CHECK_W))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .child(checkbox(theme, all, some))
            .on_click(cx.listener(move |this, _, _, cx| {
                if all {
                    this.pages.list.selection.clear();
                    cx.notify();
                } else {
                    this.select_all(cx);
                }
            }));
        let sort_mark = move |el: Div, k: SortKey| {
            el.when(k == key, |el| {
                el.child(
                    icon(if asc {
                        Icon::ChevronUp
                    } else {
                        Icon::ChevronDown
                    })
                    .size(px(12.0))
                    .text_color(theme.text_muted),
                )
            })
        };
        let title_cell = sort_mark(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child("Title"),
            SortKey::Title,
        )
        .id("col-title")
        .cursor_pointer()
        .text_color(if key == SortKey::Title {
            theme.text
        } else {
            theme.text_faint
        })
        .hover(|s| s.text_color(theme.text_muted))
        .on_click(cx.listener(|this, _, _, cx| this.set_sort(SortKey::Title, cx)));

        let mut header = div()
            .flex_none()
            .h(px(36.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(ROW_GAP))
            .pl(px(ROW_PL))
            .pr(px(PAGE_X))
            .border_b_1()
            .border_color(hairline(0.08))
            .text_size(ui_size(layout::TEXT_SMALL))
            .id("table-header")
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.pages.list.column_target = None;
                    this.pages.column_menu = Some(ev.position);
                    cx.notify();
                }),
            )
            .child(select_all)
            .child(title_cell);
        for &(c, w) in &columns {
            let k = c.sort_key();
            let label = SharedString::from(c.label());
            let head = sort_mark(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(div().truncate().child(label.clone())),
                k,
            )
            .id(c.id())
            .cursor_pointer()
            .text_color(if k == key {
                theme.text
            } else {
                theme.text_faint
            })
            .hover(|s| s.text_color(theme.text_muted))
            .on_click(cx.listener(move |this, _, _, cx| this.set_sort(k, cx)))
            .on_drag(
                ColumnDrag {
                    column: c,
                    label: label.clone(),
                },
                |d, _, _, cx| cx.new(|_| DragGhost(Some(d.label.clone()))),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.pages.list.column_target = Some(c);
                    this.pages.column_menu = Some(ev.position);
                    cx.notify();
                }),
            );
            // The resize grip sits in the gap after the header, outside the sort target.
            let grip = div()
                .id(("col-resize", c as usize))
                .absolute()
                .top_0()
                .bottom_0()
                .right(px(-(ROW_GAP + 8.0) / 2.0))
                .w(px(8.0))
                .cursor_col_resize()
                .on_drag(ColumnResize { column: c }, |_, _, _, cx| {
                    cx.new(|_| DragGhost(None))
                });
            header = header.child(
                div()
                    .relative()
                    .w(px(w))
                    .flex_none()
                    .h_full()
                    .flex()
                    .items_center()
                    .rounded(px(4.0))
                    .drag_over::<ColumnDrag>(|s, _, _, _| s.bg(wash(0.08)))
                    .on_drop(cx.listener(move |this, d: &ColumnDrag, _, cx| {
                        let dragged = d.column;
                        this.update_columns(true, cx, |l| columns::move_to(l, dragged, c));
                    }))
                    .on_drag_move(cx.listener(
                        move |this, ev: &DragMoveEvent<ColumnResize>, _, cx| {
                            if ev.drag(cx).column != c {
                                return;
                            }
                            let width = f32::from(ev.event.position.x - ev.bounds.left());
                            this.update_columns(false, cx, |l| columns::set_width(l, c, width));
                        },
                    ))
                    .child(head)
                    .child(grip),
            );
        }

        let count = rows.len();
        let rows = Arc::new(rows);
        let list = uniform_list(
            "anime-table",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let theme = Theme::of(cx).clone();
                let columns = visible_columns(this.state.read(cx));
                range
                    .map(|i| this.table_row(&theme, &rows[i], &columns, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.list_scroll)
        .size_full();

        div()
            .id("anime-table-frame")
            .size_full()
            .flex()
            .flex_col()
            // A finished resize is written once, when the drag ends over the table.
            .on_drop(cx.listener(|this, _: &ColumnResize, _, cx| {
                this.state.read(cx).save_session();
            }))
            .child(header)
            .child(div().flex_1().min_h_0().child(list))
            .into_any_element()
    }

    /// Second line under a title: format and season, then Rewatching, the next airing
    /// episode and the sync state of this entry.
    fn row_subline(theme: &Theme, state: &AppState, row: &Row, now: i64) -> Div {
        let id = row.anime.id;
        let mut what: Vec<String> = Vec::new();
        let format = format_name(row.anime.format);
        if !format.is_empty() {
            what.push(format.to_string());
        }
        let season = format_season(&row.anime.season_info(), "");
        if !season.is_empty() {
            what.push(season);
        }
        let status = |glyph: Icon, color: gpui::Hsla, text: &'static str| {
            div()
                .flex()
                .flex_row()
                .flex_none()
                .items_center()
                .gap(px(4.0))
                .text_color(color)
                .child(icon(glyph).size(px(11.0)).text_color(color))
                .child(text)
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .min_w_0()
            .overflow_hidden()
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_faint)
            .child(div().flex_none().child(what.join(" \u{b7} ")))
            .when(row.entry.status.is_rewatching(), |el| {
                el.child(seiton_ui::badge::badge_accent(theme, "Rewatching"))
            })
            .when_some(row.anime.next_airing, |el, next| {
                el.child(
                    div()
                        .flex_none()
                        .text_color(theme.text_muted)
                        .child(format!(
                            "Ep {} {}",
                            next.episode,
                            format_relative_time(next.airing_at, now, "")
                        )),
                )
            })
            .map(|el| {
                if state.failed.contains(&id) {
                    el.child(status(Icon::Warning, theme.warning, "Not synced"))
                } else if state.queued.contains(&id) {
                    el.child(status(Icon::Cloud, theme.text_muted, "Waiting to sync"))
                } else {
                    el
                }
            })
    }

    fn table_row(
        &mut self,
        theme: &Theme,
        row: &Arc<Row>,
        columns: &[(Column, f32)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.anime.id;
        let selected = self.row_selected(id);
        let lead = self.selected == Some(id);
        let selecting = self.pages.list.selection.len() > 1;
        let checked = self.pages.list.selection.contains(id);
        let score_open = self.pages.score_open == Some(id);
        let source = self.poster_of(&row.anime, cx);
        let state = self.state.read(cx);
        let fmt = state.score_format();
        let now = crate::state::AppState::now();
        let total = row.anime.total_episodes();
        let progress_text = format!(
            "{} / {}",
            row.entry.progress,
            total.map_or("?".into(), |t| t.to_string())
        );
        let ready = super::list_library::highlight_row(state, row);
        let playing = super::list_library::is_playing(state, id);
        let segments = super::list_library::progress_segments(state, row);
        let subline = Self::row_subline(theme, state, row, now);

        let step = |glyph: Icon, delta: i32, cx: &mut Context<Self>| {
            div()
                .id(ElementId::from(SharedString::from(format!(
                    "step-{}-{delta}",
                    id.0
                ))))
                .size(px(22.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(theme.text_muted)
                .hover(|s| s.bg(wash(0.06)).text_color(theme.text))
                .child(icon(glyph).size(px(11.0)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.state.update(cx, |s, cx| s.increment(id, delta, cx));
                }))
        };

        let progress = |w: f32, cx: &mut Context<Self>| {
            div()
                .w(px(w))
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(super::list_library::library_progress_bar(
                    theme,
                    segments.as_ref(),
                    row,
                )) // LIST-11
                .child(
                    div()
                        .flex_none()
                        .min_w(px(54.0))
                        .flex()
                        .justify_end()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text)
                        .child(progress_text.clone()),
                )
                .child(
                    // LIST-06: -1/+1 on hover and on the selected row.
                    div()
                        .flex()
                        .flex_row()
                        .flex_none()
                        .rounded(px(7.0))
                        .border_1()
                        .border_color(theme.border)
                        .overflow_hidden()
                        .opacity(if lead { 1.0 } else { 0.0 })
                        .group_hover("anime-row", |s| s.opacity(1.0))
                        .child(step(Icon::Minus, -1, cx))
                        .child(div().w(px(1.0)).h(px(22.0)).bg(theme.border))
                        .child(step(Icon::Plus, 1, cx)),
                )
        };

        let score_label: SharedString = if row.entry.score > 0 {
            fmt.format_or(row.entry.score, "-").into()
        } else {
            "Score".into()
        };
        let score = |w: f32, cx: &mut Context<Self>| {
            div()
                .w(px(w))
                .flex_none()
                .flex()
                .flex_row()
                .justify_end()
                .child(
                    div()
                        .id(ElementId::from(SharedString::from(format!(
                            "score-{}",
                            id.0
                        ))))
                        .relative()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .group_hover("anime-row", |s| s.border_color(theme.border))
                        .hover(|s| s.bg(wash(0.06)))
                        .cursor_pointer()
                        .text_color(if row.entry.score > 0 {
                            theme.text
                        } else {
                            theme.text_faint
                        })
                        .when(row.entry.score > 0, |el| {
                            el.child(icon(Icon::Star).size(px(11.0)).text_color(theme.text_muted))
                        })
                        .child(score_label.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.pages.score_open = if this.pages.score_open == Some(id) {
                                None
                            } else {
                                Some(id)
                            };
                            cx.notify();
                        }))
                        .when(score_open, |el| {
                            let current = row.entry.score;
                            let card = popover_card(theme).w(px(110.0)).child(
                                menu_list(("score-list", id.0 as usize)).children(
                                    fmt.steps().into_iter().map(|(v, label)| {
                                        select_row(
                                            theme,
                                            if v == 0 {
                                                "No score".to_string()
                                            } else {
                                                label
                                            },
                                            v == current,
                                        )
                                        .id(ElementId::from(SharedString::from(format!(
                                            "score-{}-{v}",
                                            id.0
                                        ))))
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.pages.score_open = None;
                                                this.state
                                                    .update(cx, |s, cx| s.set_score(id, v, cx));
                                            }),
                                        )
                                    }),
                                ),
                            );
                            el.child(float(
                                ("score-menu", id.0 as usize),
                                card,
                                26.0,
                                cx.listener(|this, _, _, cx| {
                                    this.pages.score_open = None;
                                    cx.notify();
                                }),
                            ))
                        }),
                )
        };

        // LIST-12: the anime playing in mpv gets a play mark over its cover.
        let thumb = poster(
            theme,
            ElementId::from(SharedString::from(format!("thumb-{}", id.0))),
            source,
            THUMB_W,
        )
        .when(playing, |el| {
            el.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui::black().opacity(0.45))
                    .child(icon(Icon::Play).size(px(11.0)).text_color(gpui::white())),
            )
        });
        let next = row.entry.progress + 1;

        let mut el = div()
            .id(ElementId::from(SharedString::from(format!("row-{}", id.0))))
            .group("anime-row")
            .w_full()
            .h(px(ROW_H))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(ROW_GAP))
            .pl(px(ROW_PL))
            .pr(px(PAGE_X))
            .border_b_1()
            .border_color(hairline(0.035))
            .text_size(ui_size(layout::TEXT_BODY))
            .when(selected, |el| el.bg(theme.selected_bg()))
            .when(!selected, |el| el.hover(|s| s.bg(wash(0.04))))
            .child(
                // MEDIA-06: the checkbox shows on hover and stays while several are selected.
                div()
                    .id("check")
                    .w(px(CHECK_W))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(if selecting { 1.0 } else { 0.0 })
                    .group_hover("anime-row", |s| s.opacity(1.0))
                    .child(checkbox(theme, checked && selecting, false))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.list_click(id, true, false, cx);
                    })),
            )
            .child(
                div()
                    .id("title")
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(14.0))
                    .tooltip(text_tooltip(title_tooltip(row)))
                    .child(thumb)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .when(playing, |el| el.text_color(theme.accent))
                                    .child(row.title.clone()),
                            )
                            .child(subline),
                    )
                    .when(ready, |el| {
                        el.child(
                            play_pill(theme, next)
                                .id("play-pill")
                                .tooltip(text_tooltip(format!("Episode {next} is in your library")))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.state.update(cx, |s, cx| s.play_next(id, cx));
                                })),
                        )
                    }),
            );
        for &(c, w) in columns {
            let text = |t: String, tip: Option<String>| {
                div()
                    .id(c.id())
                    .w(px(w))
                    .flex_none()
                    .truncate()
                    .text_color(theme.text_muted)
                    .child(t)
                    .when_some(tip, |el, tip| el.tooltip(text_tooltip(tip)))
                    .into_any_element()
            };
            let cell = match c {
                Column::Progress => progress(w, cx).into_any_element(),
                Column::Score => score(w, cx).into_any_element(),
                Column::Duration => text(
                    seiton_core::format::format_duration_minutes(
                        row.anime.duration.unwrap_or(0),
                        "-",
                    ),
                    None,
                ),
                Column::Rewatches => text(
                    seiton_core::format::format_number(row.entry.repeat as i64, "-"),
                    None,
                ),
                Column::Average => text(
                    seiton_core::score::format_average(row.anime.average_score, "-"),
                    None,
                ),
                Column::Type => text(format_name(row.anime.format).to_string(), None),
                Column::Season => text(
                    format_season(&row.anime.season_info(), "-"),
                    (!row.anime.start_date.is_empty()).then(|| {
                        format_date_range(&row.anime.start_date, &row.anime.end_date, "?")
                    }),
                ),
                Column::Started => text(row.entry.started_at.display("-"), None),
                Column::Completed => text(row.entry.completed_at.display("-"), None),
                Column::Updated => text(
                    format_relative_time(row.entry.updated_at, now, "-"),
                    Some(absolute_time(row.entry.updated_at)),
                ),
                Column::Notes => {
                    let notes = row.entry.notes.trim().to_string();
                    let tip = (!notes.is_empty()).then(|| notes.clone());
                    text(if notes.is_empty() { "-".into() } else { notes }, tip)
                }
            };
            el = el.child(cell);
        }
        Self::row_events(el, id, cx).into_any_element()
    }

    /// Header right-click menu: move the clicked column, show/hide columns, reset (LIST-02).
    pub(crate) fn render_column_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let position = self.pages.column_menu?;
        let theme = Theme::of(cx).clone();
        let layout_now = column_layout(self.state.read(cx));
        let mut card = popover_card(&theme).w(px(190.0));
        if let Some(target) = self.pages.list.column_target {
            card = card.child(menu_heading(&theme, target.label()));
            for (key, label, delta) in [
                ("colmove-left", "Move left", -1),
                ("colmove-right", "Move right", 1),
            ] {
                let enabled = columns::can_move(&layout_now, target, delta);
                card = card.child(
                    seiton_ui::menu::menu_row(&theme, false)
                        .id(key)
                        .when(!enabled, |el| el.opacity(0.4))
                        .child(div().w(px(14.0)))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pages.column_menu = None;
                            this.update_columns(true, cx, |l| columns::move_by(l, target, delta));
                        })),
                );
            }
            card = card.child(seiton_ui::menu::menu_separator());
        }
        for l in &layout_now {
            let (c, on) = (l.column, l.visible);
            card = card.child(
                seiton_ui::menu::menu_row(&theme, false)
                    .id(ElementId::from(SharedString::from(format!(
                        "colvis-{}",
                        c.id()
                    ))))
                    .child(if on {
                        icon(Icon::Check)
                            .size(px(14.0))
                            .text_color(theme.text)
                            .into_any_element()
                    } else {
                        div().w(px(14.0)).into_any_element()
                    })
                    .child(c.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_columns(true, cx, |l| {
                            columns::toggle_visible(l, c);
                            true
                        });
                    })),
            );
        }
        card = card.child(seiton_ui::menu::menu_separator()).child(
            seiton_ui::menu::menu_row(&theme, false)
                .id("colvis-reset")
                .child(div().w(px(14.0)))
                .child("Reset to defaults")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.pages.column_menu = None;
                    this.state.update(cx, |s, cx| {
                        s.session.list.columns.clear();
                        s.save_session();
                        cx.notify();
                    })
                })),
        );
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(position)
                    .snap_to_window_with_margin(px(8.0))
                    .child(
                        div()
                            .id("column-menu")
                            .occlude()
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.pages.column_menu = None;
                                cx.notify();
                            }))
                            .child(seiton_ui::frost::frosted(layout::CARD_RADIUS, card)),
                    ),
            )
            .priority(1)
            .into_any_element(),
        )
    }

    fn cards(
        &mut self,
        theme: &Theme,
        rows: Vec<Arc<Row>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Cards per line from the content width (window minus sidebar, card inset, margins).
        let sidebar = if self.state.read(cx).sidebar_collapsed {
            8.0
        } else {
            layout::SIDEBAR_WIDTH
        };
        let width = f32::from(window.viewport_size().width) - sidebar - 8.0 - 2.0 * PAGE_X;
        let per_line = ((width + CARD_GAP) / (CARD_W + CARD_GAP)).floor().max(1.0) as usize;
        let lines = rows.len().div_ceil(per_line);
        let rows = Arc::new(rows);
        let _ = theme;
        uniform_list(
            "anime-cards",
            lines,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let theme = Theme::of(cx).clone();
                range
                    .map(|line| {
                        let start = line * per_line;
                        let end = (start + per_line).min(rows.len());
                        div()
                            .w_full()
                            .h(px(CARD_ROW_H))
                            .px(px(PAGE_X))
                            .flex()
                            .flex_row()
                            .gap(px(CARD_GAP))
                            .children(
                                rows[start..end]
                                    .iter()
                                    .map(|r| this.card_item(&theme, r, cx)),
                            )
                            .into_any_element()
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.list_scroll)
        .size_full()
        .into_any_element()
    }

    /// LIST-04 card: poster with progress over its foot, the Play pill and a selection box,
    /// then the title and "Type · score".
    fn card_item(&mut self, theme: &Theme, row: &Arc<Row>, cx: &mut Context<Self>) -> AnyElement {
        let id = row.anime.id;
        let selected = self.row_selected(id);
        let selecting = self.pages.list.selection.len() > 1;
        let checked = self.pages.list.selection.contains(id);
        let source = self.poster_of(&row.anime, cx);
        let state = self.state.read(cx);
        let playing = super::list_library::is_playing(state, id);
        let ready = super::list_library::highlight_row(state, row);
        let segments = super::list_library::progress_segments(state, row);
        let waiting = state.queued.contains(&id);
        let fmt = state.score_format();
        let total = row
            .anime
            .total_episodes()
            .map_or("?".to_string(), |t| t.to_string());
        let score = if row.entry.score > 0 {
            fmt.format_or(row.entry.score, "-")
        } else {
            seiton_core::score::format_average(row.anime.average_score, "-")
        };
        let caption = [
            format_name(row.anime.format).to_string(),
            score,
            if waiting {
                "waiting to sync".to_string()
            } else {
                String::new()
            },
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" \u{b7} ");
        let next = row.entry.progress + 1;

        let step = |glyph: Icon, delta: i32, cx: &mut Context<Self>| {
            div()
                .id(ElementId::from(SharedString::from(format!(
                    "card-step-{}-{delta}",
                    id.0
                ))))
                .size(px(20.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.0))
                .cursor_pointer()
                .bg(gpui::white().opacity(0.16))
                .hover(|s| s.bg(gpui::white().opacity(0.28)))
                .child(icon(glyph).size(px(10.0)).text_color(gpui::white()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.state.update(cx, |s, cx| s.increment(id, delta, cx));
                }))
        };
        let foot = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .px(px(8.0))
            .pt(px(6.0))
            .pb(px(8.0))
            .bg(gpui::black().opacity(0.55))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(gpui::white())
                    .child(format!("{} / {total}", row.entry.progress))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(2.0))
                            .opacity(0.0)
                            .group_hover("anime-card", |s| s.opacity(1.0))
                            .child(step(Icon::Minus, -1, cx))
                            .child(step(Icon::Plus, 1, cx)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .child(super::list_library::library_progress_bar(
                        theme,
                        segments.as_ref(),
                        row,
                    )),
            );
        let cover = poster(
            theme,
            ElementId::from(SharedString::from(format!("poster-{}", id.0))),
            source,
            CARD_W,
        )
        .child(foot)
        .map(|el| {
            if playing {
                el.child(super::list_library::playing_badge(theme))
            } else if ready {
                el.child(
                    div().absolute().top(px(8.0)).left(px(8.0)).child(
                        play_pill(theme, next)
                            .bg(theme.float_bg())
                            .id("card-play-pill")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.state.update(cx, |s, cx| s.play_next(id, cx));
                            })),
                    ),
                )
            } else {
                el
            }
        })
        .child(
            div()
                .id("card-check")
                .absolute()
                .top(px(8.0))
                .right(px(8.0))
                .opacity(if selecting { 1.0 } else { 0.0 })
                .group_hover("anime-card", |s| s.opacity(1.0))
                .child(
                    checkbox(theme, checked && selecting, false)
                        .when(!(checked && selecting), |el| {
                            el.bg(gpui::black().opacity(0.35))
                        }),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.list_click(id, true, false, cx);
                })),
        );
        let el = div()
            .id(ElementId::from(SharedString::from(format!(
                "card-{}",
                id.0
            ))))
            .group("anime-card")
            .w(px(CARD_W))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(7.0))
            .rounded(px(10.0))
            .cursor_pointer()
            .when(selected, |el| el.bg(theme.selected_bg()))
            .tooltip(text_tooltip(title_tooltip(row)))
            .child(cover)
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .line_height(ui_size(17.0))
                    // Two lines, always: captions line up across a row of cards.
                    .h(ui_size(34.0))
                    .overflow_hidden()
                    .child(row.title.clone()),
            )
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .truncate()
                    .child(caption),
            );
        Self::row_events(el, id, cx).into_any_element()
    }
}
