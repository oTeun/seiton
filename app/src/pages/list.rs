//! Anime List page (LIST-01..17): per-group table or cards, sorting, filter syntax, inline
//! progress/score edits, context menu, column reorder/resize, multi-selection and tooltips.
//! Both views are virtualized.

use seiton_ui::typography::ui_size;
use std::sync::Arc;

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Div, DragMoveEvent, ElementId,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, uniform_list,
};
use seiton_core::filter::{FilterItem, ListFilter};
use seiton_core::format::{format_date_range, format_name, format_season};
use seiton_core::{AnimeId, ListGroup};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{float, menu_heading, menu_list, popover_card, select_row};
use seiton_ui::tabs::{tab, tab_bar};
use seiton_ui::theme::{Theme, hairline, layout, wash};

use super::columns::{self, Column, ColumnLayout};
use super::{card, empty_state};
use crate::shell::{ContextMenu, Shell};
use crate::state::{AppState, ListView, Row};

const ROW_H: f32 = 40.0;
const CARD_W: f32 = 140.0;
const CARD_GAP: f32 = 16.0;
/// Card height: poster (1.5 x width) + two text lines + gaps.
const CARD_ROW_H: f32 = CARD_W * 1.5 + 34.0 + 17.0 + 12.0 + CARD_GAP;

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

/// Rows of `group`, filtered (LIST-08 text, LIST-13 field syntax) and sorted per the session.
pub fn visible_rows(state: &AppState, group: ListGroup, filter: &str) -> Vec<Arc<Row>> {
    let key = SortKey::from_id(&state.session.list.sort_column);
    let asc = state.session.list.sort_ascending;
    let parsed = ListFilter::parse(filter);
    let score_format = state.score_format();
    let mut rows: Vec<Arc<Row>> = state
        .rows_in(group)
        .filter(|r| {
            parsed.is_empty()
                || parsed.matches(&FilterItem {
                    anime: &r.anime,
                    entry: Some(&r.entry),
                    user: state.user.get(&r.anime.id),
                    display_title: &r.title,
                    score_format,
                })
        })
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

fn caption(row: &Row) -> SharedString {
    let total = row
        .anime
        .total_episodes()
        .map_or("?".to_string(), |t| t.to_string());
    format!(
        "{} / {total} · {}",
        row.entry.progress,
        format_name(row.anime.format)
    )
    .into()
}

impl Shell {
    pub(crate) fn list_body(
        &mut self,
        theme: &Theme,
        group: ListGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self.state.read(cx);
        let view = state.list_view();
        let rows = visible_rows(state, group, &self.filter);
        let total = state.list_counts[group as usize];
        let ids: Vec<AnimeId> = rows.iter().map(|r| r.anime.id).collect();
        let selected_count = self.pages.list.selection.in_order(&ids).len();

        let switcher = tab_bar()
            .child(
                tab(theme, "Table", view == ListView::Table)
                    .id("view-table")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |s, cx| s.set_list_view(ListView::Table, cx))
                    })),
            )
            .child(
                tab(theme, "Cards", view == ListView::Cards)
                    .id("view-cards")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |s, cx| s.set_list_view(ListView::Cards, cx))
                    })),
            );
        let right = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .when(selected_count > 1, |el| {
                el.child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_muted)
                        .child(format!("{selected_count} selected")),
                )
            })
            .child(self.sort_select(theme, cx))
            .child(self.list_more_menu(theme, cx));
        let toolbar = div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(switcher)
            .child(right);

        let content: AnyElement = if total == 0 {
            empty_state(
                theme,
                Icon::List,
                "Nothing here",
                "Entries with this status will appear here. Add anime from Search.",
            )
            .into_any_element()
        } else if rows.is_empty() {
            empty_state(
                theme,
                Icon::Search,
                "No items found.",
                "Nothing matches the filter.",
            )
            .into_any_element()
        } else if view == ListView::Table {
            self.table(theme, rows, cx)
        } else {
            self.cards(theme, rows, window, cx)
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(toolbar)
            .child(div().flex_1().min_h_0().child(content))
            .into_any_element()
    }

    fn sort_select(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let (key, asc) = {
            let l = &self.state.read(cx).session.list;
            (SortKey::from_id(&l.sort_column), l.sort_ascending)
        };
        let open = self.select_open == Some("sort");
        div()
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child("Sort"),
            )
            .child(
                div()
                    .relative()
                    .w(px(150.0))
                    .child(
                        seiton_ui::menu::select_trigger(theme, key.label(), open)
                            .id("sort-trigger")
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
                        let card =
                            popover_card(theme)
                                .w(px(150.0))
                                .children(SortKey::ALL.map(|k| {
                                    select_row(theme, k.label(), k == key)
                                        .id(ElementId::from(SharedString::from(format!(
                                            "sort-{}",
                                            k.id()
                                        ))))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.select_open = None;
                                            this.set_sort(k, cx);
                                        }))
                                }));
                        el.child(float("sort-menu", card, 34.0, Shell::dismiss_select(cx)))
                    }),
            )
            .child(
                seiton_ui::button::icon_button(
                    theme,
                    if asc {
                        Icon::ChevronUp
                    } else {
                        Icon::ChevronDown
                    },
                    true,
                )
                .id("sort-direction")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, cx| {
                        s.session.list.sort_ascending = !s.session.list.sort_ascending;
                        s.save_session();
                        cx.notify();
                    })
                })),
            )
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
            .h(px(30.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.0))
            .px(px(12.0))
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
                .right(px(-12.0))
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
        let score_open = self.pages.score_open == Some(id);
        let state = self.state.read(cx);
        let fmt = state.score_format();
        let now = crate::state::AppState::now();
        let total = row.anime.total_episodes();
        let progress_text = format!(
            "{}/{}",
            row.entry.progress,
            total.map_or("?".into(), |t| t.to_string())
        );
        let rewatch = row.entry.status.is_rewatching();
        let highlight = super::list_library::highlight_row(state, row);
        let playing = super::list_library::is_playing(state, id);
        let segments = super::list_library::progress_segments(state, row);

        let step = |glyph: Icon, delta: i32, cx: &mut Context<Self>| {
            seiton_ui::button::icon_button(theme, glyph, true)
                .size(px(20.0))
                .id(ElementId::from(SharedString::from(format!(
                    "step-{}-{delta}",
                    id.0
                ))))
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
                .gap(px(6.0))
                .child(super::list_library::library_progress_bar(
                    theme,
                    segments.as_ref(),
                    row,
                )) // LIST-11
                .child(
                    div()
                        .w(px(52.0))
                        .flex_none()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_muted)
                        .child(progress_text.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_none()
                        .gap(px(2.0))
                        .opacity(if lead { 1.0 } else { 0.0 })
                        .group_hover("anime-row", |s| s.opacity(1.0))
                        .child(step(Icon::Minus, -1, cx))
                        .child(step(Icon::Plus, 1, cx)),
                )
        };

        let score_label = fmt.format_or(row.entry.score, "-");
        let score = |w: f32, cx: &mut Context<Self>| {
            div()
                .id(ElementId::from(SharedString::from(format!(
                    "score-{}",
                    id.0
                ))))
                .relative()
                .w(px(w))
                .flex_none()
                .cursor_pointer()
                .text_color(if row.entry.score > 0 {
                    theme.text
                } else {
                    theme.text_faint
                })
                .hover(|s| s.text_color(theme.text))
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
                    let card = popover_card(theme).w(px(96.0)).child(
                        menu_list(("score-list", id.0 as usize)).children(
                            fmt.steps().into_iter().map(|(v, label)| {
                                select_row(
                                    theme,
                                    if v == 0 { "-".to_string() } else { label },
                                    v == current,
                                )
                                .id(ElementId::from(SharedString::from(format!(
                                    "score-{}-{v}",
                                    id.0
                                ))))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.pages.score_open = None;
                                        this.state.update(cx, |s, cx| s.set_score(id, v, cx));
                                    },
                                ))
                            }),
                        ),
                    );
                    el.child(float(
                        ("score-menu", id.0 as usize),
                        card,
                        22.0,
                        cx.listener(|this, _, _, cx| {
                            this.pages.score_open = None;
                            cx.notify();
                        }),
                    ))
                })
        };

        let mut el = div()
            .id(ElementId::from(SharedString::from(format!("row-{}", id.0))))
            .group("anime-row")
            .w_full()
            .h(px(ROW_H))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.0))
            .px(px(12.0))
            .border_b_1()
            .border_color(hairline(0.05))
            .text_size(ui_size(layout::TEXT_BODY))
            .when(selected, |el| el.bg(theme.selected_bg()))
            .when(!selected && highlight, |el| {
                el.bg(super::list_library::highlight_bg(theme)) // LIST-12
            })
            .when(!selected, |el| el.hover(|s| s.bg(wash(0.04))))
            .child(
                div()
                    .id("title")
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .tooltip(text_tooltip(title_tooltip(row)))
                    // LIST-12: the row of the anime playing in mpv.
                    .when(playing, |el| {
                        el.child(
                            icon(Icon::Play)
                                .flex_none()
                                .size(px(12.0))
                                .text_color(theme.accent),
                        )
                    })
                    .child(
                        div()
                            .truncate()
                            .when(playing, |el| {
                                el.text_color(theme.accent)
                                    .font_weight(gpui::FontWeight::MEDIUM)
                            })
                            .child(row.title.clone()),
                    )
                    .when(rewatch, |el| {
                        el.child(seiton_ui::badge::badge(theme, "Rewatching"))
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
                    seiton_core::format::format_relative_time(row.entry.updated_at, now, "-"),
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
        // Cards per line from the content width (window minus sidebar, card inset, padding).
        let sidebar = if self.state.read(cx).sidebar_collapsed {
            8.0
        } else {
            layout::SIDEBAR_WIDTH
        };
        let width = f32::from(window.viewport_size().width) - sidebar - 8.0 - 48.0;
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

    fn card_item(&mut self, theme: &Theme, row: &Arc<Row>, cx: &mut Context<Self>) -> AnyElement {
        let id = row.anime.id;
        let selected = self.row_selected(id);
        let playing = super::list_library::is_playing(self.state.read(cx), id);
        let source = self.poster_of(&row.anime, cx);
        let el = div()
            .id(ElementId::from(SharedString::from(format!(
                "card-{}",
                id.0
            ))))
            .rounded(px(8.0))
            .cursor_pointer()
            .when(selected, |el| el.bg(theme.selected_bg()))
            .tooltip(text_tooltip(title_tooltip(row)))
            .child(card(
                theme,
                ElementId::from(SharedString::from(format!("poster-{}", id.0))),
                source,
                CARD_W,
                row.title.clone(),
                caption(row),
            ))
            .when(playing, |el| {
                el.relative()
                    .child(super::list_library::playing_badge(theme))
            });
        Self::row_events(el, id, cx).into_any_element()
    }
}
