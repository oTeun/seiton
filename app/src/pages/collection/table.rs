//! Table mode of the collection view (LIST-02/03/06/07/17, SRCH-02): the column headers with
//! sort, drag-reorder, edge resize and the show/hide menu, then one shared row per anime with
//! the page's cells. Progress and score stay editable in place for list entries.

use gpui::{
    AnyElement, AppContext as _, Context, Div, DragMoveEvent, ElementId, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use seiton_core::format::{
    format_date_range, format_duration_minutes, format_name, format_number, format_relative_time,
    format_season,
};
use seiton_core::preview::compact_count;
use seiton_core::query::{Sort, SortKey};
use seiton_core::score::format_average;
use seiton_core::{Anime, ListEntry, ListGroup, ScoreFormat};
use seiton_ui::anime::{CHECK_W, RowSlots, anime_row, checkbox, status_dot};
use seiton_ui::cut_text::cut_text;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{float, menu_heading, menu_list, popover_card, select_row};
use seiton_ui::score::{score_field, score_text};
use seiton_ui::theme::{Theme, hairline, layout, wash};
use seiton_ui::typography::ui_size;

use super::columns::{self, Column};
use super::page::CollectionPage;
use super::{Item, PAGE_X, ROW_PL, column_layout};
use crate::pages::anime_item::{Collection, ItemHost as _, ItemScope};
use crate::pages::cards::CardHost as _;
use crate::pages::list_library::is_next_available;
use crate::pages::schedule::SOON_SECS;
use crate::state::{AppState, Row};

const ROW_GAP: f32 = 24.0;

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
pub struct DragGhost(Option<SharedString>);

impl Render for DragGhost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx);
        match &self.0 {
            Some(label) => div()
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(layout::CONTROL_RADIUS))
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
/// Width of the Play column in table rows.
const PLAY_COL_W: f32 = 76.0;

fn absolute_time(t: i64) -> String {
    if t <= 0 {
        return "\u{2013}".into();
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
fn title_tooltip(title: &str, anime: &Anime, row: Option<&Row>) -> String {
    let mut lines = vec![title.to_string()];
    let t = &anime.titles;
    for alt in [&t.romaji, &t.english, &t.native] {
        if !alt.is_empty() && !lines.iter().any(|l| l == alt) {
            lines.push(alt.clone());
        }
    }
    if let Some(r) = row
        && !r.entry.notes.trim().is_empty()
    {
        lines.push(format!("Notes: {}", r.entry.notes.trim()));
    }
    lines.join("\n")
}

/// The value of `key` as its column writes it, empty when unknown. Progress and score have
/// cells of their own.
pub(super) fn sort_text(
    key: SortKey,
    anime: &Anime,
    entry: Option<&ListEntry>,
    now: i64,
) -> String {
    match key {
        SortKey::Relevance | SortKey::Title | SortKey::Progress | SortKey::Score => String::new(),
        SortKey::Duration => format_duration_minutes(anime.duration.unwrap_or(0), ""),
        SortKey::Rewatches => {
            entry.map_or_else(String::new, |e| format_number(e.repeat as i64, ""))
        }
        SortKey::Average => format_average(anime.average_score, ""),
        SortKey::Popularity => anime
            .popularity
            .filter(|p| *p > 0)
            .map_or_else(String::new, compact_count),
        SortKey::Type => anime
            .format
            .map_or_else(String::new, |f| format_name(Some(f)).to_string()),
        SortKey::Season => format_season(&anime.season_info(), ""),
        SortKey::Episodes => anime
            .total_episodes()
            .map_or_else(String::new, |n| n.to_string()),
        SortKey::Started => entry.map_or_else(String::new, |e| e.started_at.display("")),
        SortKey::Completed => entry.map_or_else(String::new, |e| e.completed_at.display("")),
        SortKey::Updated => {
            entry.map_or_else(String::new, |e| format_relative_time(e.updated_at, now, ""))
        }
        SortKey::Notes => entry.map_or_else(String::new, |e| e.notes.trim().to_string()),
    }
}

/// The list status cell: a coloured dot, the status and progress where it counts.
fn list_cell(theme: &Theme, row: Option<&Row>, episodes: Option<u32>) -> Div {
    match row {
        Some(r) => {
            let g = r.entry.status.group();
            let p = r.entry.progress;
            let counts = matches!(
                g,
                ListGroup::Watching | ListGroup::Paused | ListGroup::Dropped
            );
            let text = match episodes {
                Some(total) if counts && p > 0 => format!("{} \u{b7} {p} / {total}", g.name()),
                None if counts && p > 0 => format!("{} \u{b7} {p}", g.name()),
                _ => g.name().to_string(),
            };
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text)
                .child(status_dot(theme, g, false))
                .child(div().truncate().child(cut_text(text)))
        }
        None => div()
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_faint)
            .child("\u{2013}"),
    }
}

/// The sort direction arrow on the header of `k` while `sort` sorts by it.
fn sort_mark(el: Div, k: Option<SortKey>, sort: Sort, theme: &Theme) -> Div {
    el.when(k.is_some() && k == Some(sort.key), |el| {
        el.child(
            icon(if sort.ascending {
                Icon::ChevronUp
            } else {
                Icon::ChevronDown
            })
            .size(px(12.0))
            .text_color(theme.text_muted),
        )
    })
}

impl CollectionPage {
    /// Column headers: select all, Title, then the visible columns (LIST-02/03).
    pub(crate) fn table_header(
        &mut self,
        c: Collection,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let sort = self.sort_in_force(c);
        let caps = self.caps(c);
        let columns = columns::visible(&column_layout(self.state.read(cx), c));
        let select_all = self.select_all_cell(c, theme, cx);
        let title_cell = Self::title_head(c, sort, theme, cx);
        let mut header = div()
            .flex_none()
            // Full width wherever it is mounted: as a line of the scrolling list it would
            // shrink to its content and the columns would no longer sit over their cells.
            .w_full()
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
                    this.column_target = None;
                    this.column_menu = Some(ev.position);
                    cx.notify();
                }),
            )
            // A finished resize is written once, when the drag ends over the header.
            .on_drop(cx.listener(|this, _: &ColumnResize, _, cx| {
                this.state.read(cx).save_session();
            }))
            .child(select_all)
            .child(title_cell);
        for &(col, w) in &columns {
            let k = col.sort_key().filter(|k| caps.supports_sort(*k));
            header = header.child(Self::column_head(c, col, w, k, sort, theme, cx));
        }
        header
    }

    /// The header's checkbox: selects every shown item, or clears them all.
    fn select_all_cell(
        &self,
        c: Collection,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let order_len = self.items.order(c).len();
        let (all, some) = {
            // `set_order` keeps the selection within `order`, so `len()` is O(1).
            let hits = self.items.selection(c).len();
            (hits > 0 && hits == order_len, hits > 0)
        };
        div()
            .id("select-all")
            .w(px(CHECK_W))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(checkbox(theme, all, some))
            .on_click(cx.listener(move |this, _, _, cx| {
                if all {
                    this.items.selection_mut(c).clear();
                    cx.notify();
                } else {
                    this.select_all(cx);
                }
            }))
    }

    /// The Title header: always there, sorts by title.
    fn title_head(
        c: Collection,
        sort: Sort,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        sort_mark(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child("Title"),
            Some(SortKey::Title),
            sort,
            theme,
        )
        .id("col-title")
        .cursor_pointer()
        .text_color(if sort.key == SortKey::Title {
            theme.text
        } else {
            theme.text_faint
        })
        .hover(|s| s.text_color(theme.text_muted))
        .on_click(cx.listener(move |this, _, _, cx| this.set_sort_key(c, SortKey::Title, cx)))
    }

    /// One column's header `w` wide: sorts by `k` when the source can, drags to reorder,
    /// resizes at its grip and opens the column menu on right click.
    #[allow(clippy::too_many_arguments)] // the column, its place and the sort it shows
    fn column_head(
        c: Collection,
        col: Column,
        w: f32,
        k: Option<SortKey>,
        sort: Sort,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let label = SharedString::from(col.label());
        let head = sort_mark(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(div().truncate().child(cut_text(label.clone()))),
            k,
            sort,
            theme,
        )
        .id(col.id())
        .text_color(if k.is_some() && k == Some(sort.key) {
            theme.text
        } else {
            theme.text_faint
        })
        .when_some(k, |el, k| {
            el.cursor_pointer()
                .hover(|s| s.text_color(theme.text_muted))
                .on_click(cx.listener(move |this, _, _, cx| this.set_sort_key(c, k, cx)))
        })
        .on_drag(
            ColumnDrag {
                column: col,
                label: label.clone(),
            },
            |d, _, _, cx| cx.new(|_| DragGhost(Some(d.label.clone()))),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.column_target = Some(col);
                this.column_menu = Some(ev.position);
                cx.notify();
            }),
        );
        // The resize grip sits in the gap after the header, outside the sort target.
        let grip = div()
            .id(("col-resize", col as usize))
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(-(ROW_GAP + 8.0) / 2.0))
            .w(px(8.0))
            .cursor_col_resize()
            .on_drag(ColumnResize { column: col }, |_, _, _, cx| {
                cx.new(|_| DragGhost(None))
            });
        div()
            .relative()
            .w(px(w))
            .flex_none()
            .h_full()
            .flex()
            .items_center()
            .rounded(px(layout::RADIUS_SM))
            .drag_over::<ColumnDrag>(|s, _, _, _| s.bg(wash(0.08)))
            .on_drop(cx.listener(move |this, d: &ColumnDrag, _, cx| {
                let dragged = d.column;
                this.update_columns(c, true, cx, |l| columns::move_to(l, dragged, col));
            }))
            .on_drag_move(
                cx.listener(move |this, ev: &DragMoveEvent<ColumnResize>, _, cx| {
                    if ev.drag(cx).column != col {
                        return;
                    }
                    let width = f32::from(ev.event.position.x - ev.bounds.left());
                    this.update_columns(c, false, cx, |l| columns::set_width(l, col, width));
                }),
            )
            .child(head)
            .child(grip)
    }

    /// Second line under a title: format and season, then Rewatching, the next airing
    /// episode and the sync state of a list entry.
    fn row_subline(
        theme: &Theme,
        state: &AppState,
        anime: &Anime,
        row: Option<&Row>,
        now: i64,
    ) -> Div {
        let id = anime.id;
        let mut what: Vec<String> = Vec::new();
        let format = anime.format.map_or("", |f| format_name(Some(f)));
        if !format.is_empty() {
            what.push(format.to_string());
        }
        let season = format_season(&anime.season_info(), "");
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
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(cut_text(what.join(" \u{b7} "))),
            )
            .when(row.is_some_and(|r| r.entry.status.is_rewatching()), |el| {
                el.child(seiton_ui::badge::badge_accent(theme, "Rewatching"))
            })
            .when_some(
                anime.next_airing.filter(|n| n.airing_at > now),
                |el, next| {
                    let soon = row.is_some() && next.airing_at - now < SOON_SECS;
                    el.child(
                        div()
                            .flex_none()
                            .text_color(if soon { theme.accent } else { theme.text_muted })
                            .child(format!(
                                "Ep {} {}",
                                next.episode,
                                format_relative_time(next.airing_at, now, "")
                            )),
                    )
                },
            )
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

    /// One table row of `item` with the visible columns of `c`.
    pub(crate) fn collection_row(
        &mut self,
        c: Collection,
        theme: &Theme,
        item: &Item,
        columns: &[(Column, f32)],
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let anime = item.anime();
        let id = anime.id;
        let scope = ItemScope::In(c);
        let m = self.row_model(anime, "row", scope, (ROW_PL, PAGE_X), cx);
        let preview = self.preview_fn(id, cx);
        let (row, subline, ready, tip) = {
            let state = self.state.read(cx);
            let row = match item {
                Item::Listed(r) => Some(r.clone()),
                Item::Remote(_) => state.row(id).cloned(),
            };
            let subline = Self::row_subline(theme, state, anime, row.as_deref(), now);
            let ready = row.as_ref().is_some_and(|r| is_next_available(state, r));
            let tip = title_tooltip(&m.title, anime, row.as_deref());
            (row, subline, ready, tip)
        };
        let cells: Vec<AnyElement> = columns
            .iter()
            .map(|&(col, w)| {
                self.cell(
                    theme,
                    col,
                    w,
                    anime,
                    row.as_deref(),
                    m.state.selected,
                    now,
                    cx,
                )
            })
            .collect();
        let next = row.as_ref().map_or(1, |r| r.entry.progress + 1);
        let slots = RowSlots {
            check: Some(Self::check_slot(theme, id, c, m.state.checked, false, cx)),
            subline: Some(subline.into_any_element()),
            // Play gets a column of its own, so the pills line up row to row (D6).
            trailing: Some(
                div()
                    .w(px(PLAY_COL_W))
                    .flex_none()
                    .flex()
                    .flex_row()
                    .children(ready.then(|| {
                        Self::play_slot(
                            seiton_ui::anime::play_pill(theme, next),
                            "row-play",
                            id,
                            None,
                            cx,
                        )
                    }))
                    .into_any_element(),
            ),
            cells,
            preview: Some(preview),
            title_tip: Some(tip.into()),
        };
        Self::item_events(anime_row(theme, &m, slots), id, scope, cx).into_any_element()
    }

    /// One cell of a row. Progress and score are editable for list entries (LIST-06/07).
    #[allow(clippy::too_many_arguments)] // a cell = its column, width, anime, entry and state
    fn cell(
        &mut self,
        theme: &Theme,
        col: Column,
        w: f32,
        anime: &Anime,
        row: Option<&Row>,
        lead: bool,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = |t: String, tip: Option<String>| {
            div()
                .id(col.id())
                .w(px(w))
                .flex_none()
                .truncate()
                .text_color(theme.text_muted)
                .map(|el| match tip {
                    Some(tip) => el.child(t).tooltip(text_tooltip(tip)),
                    None => el.child(cut_text(t)),
                })
                .into_any_element()
        };
        let entry = row.map(|r| &r.entry);
        match col {
            Column::Progress => match row {
                Some(r) => self.progress_cell(theme, w, r, lead, cx),
                None => text("\u{2013}".into(), None),
            },
            Column::Score => match row {
                Some(r) => self.score_cell(theme, w, r, cx),
                None => text("\u{2013}".into(), None),
            },
            Column::Duration
            | Column::Rewatches
            | Column::Average
            | Column::Type
            | Column::Started
            | Column::Completed
            | Column::Episodes
            | Column::Popularity => {
                let value = col.sort_key().map(|k| sort_text(k, anime, entry, now));
                text(
                    value
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| "\u{2013}".into()),
                    None,
                )
            }
            Column::Season => text(
                format_season(&anime.season_info(), "\u{2013}"),
                (!anime.start_date.is_empty())
                    .then(|| format_date_range(&anime.start_date, &anime.end_date, "?")),
            ),
            Column::Updated => match entry {
                Some(e) => {
                    let updated_at = e.updated_at;
                    div()
                        .id(col.id())
                        .w(px(w))
                        .flex_none()
                        .truncate()
                        .text_color(theme.text_muted)
                        .child(format_relative_time(updated_at, now, "\u{2013}"))
                        .tooltip(move |window, cx| {
                            text_tooltip(absolute_time(updated_at))(window, cx)
                        })
                        .into_any_element()
                }
                None => text("\u{2013}".into(), None),
            },
            Column::Notes => {
                let notes = entry
                    .map(|e| e.notes.trim().to_string())
                    .unwrap_or_default();
                let tip = (!notes.is_empty()).then(|| notes.clone());
                text(
                    if notes.is_empty() {
                        "\u{2013}".into()
                    } else {
                        notes
                    },
                    tip,
                )
            }
            Column::MyList => div()
                .w(px(w))
                .flex_none()
                .min_w_0()
                .child(list_cell(theme, row, anime.total_episodes()))
                .into_any_element(),
        }
    }

    /// LIST-06/11: the progress bar, "3 / 12" and -1/+1 on hover and on the lead row.
    fn progress_cell(
        &mut self,
        theme: &Theme,
        w: f32,
        row: &Row,
        lead: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.anime.id;
        let model = super::super::cards::progress_model(self.state.read(cx), row);
        let flash = self.state.read(cx).edit_flash(id);
        let step = |glyph: Icon, delta: i32, cx: &mut Context<Self>| {
            div()
                .id(ElementId::NamedInteger(
                    if delta < 0 { "step-dec" } else { "step-inc" }.into(),
                    id.0 as u64,
                ))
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
        div()
            .w(px(w))
            .flex_none()
            .overflow_hidden()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(seiton_ui::anime::progress_bar(
                theme,
                ElementId::NamedInteger("row-progress".into(), id.0 as u64),
                &model,
            ))
            .child(
                div()
                    .flex_none()
                    .min_w(px(54.0))
                    .flex()
                    .justify_end()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .font_features(seiton_ui::typography::tabular())
                    .text_color(seiton_ui::hover::blend(theme.text, theme.accent, flash))
                    .child(model.label.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .rounded(px(layout::MENU_ITEM_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .opacity(if lead { 1.0 } else { 0.0 })
                    .group_hover("anime-row", |s| s.opacity(1.0))
                    .child(step(Icon::Minus, -1, cx))
                    .child(div().w(px(1.0)).h(px(22.0)).bg(theme.border))
                    .child(step(Icon::Plus, 1, cx)),
            )
            .into_any_element()
    }

    /// LIST-07: the score with its inline popover.
    fn score_cell(
        &mut self,
        theme: &Theme,
        w: f32,
        row: &Row,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.anime.id;
        let score_open = self.score_open == Some(id);
        let fmt = self.state.read(cx).score_format();
        let current = row.entry.score;
        // Unscored is a quiet dash; the outline shows on row hover (D2).
        let label: SharedString = if current > 0 {
            fmt.format_or(current, "\u{2013}").into()
        } else {
            "\u{2013}".into()
        };
        const SCORE_TRIGGER_H: f32 = 26.0;
        div()
            .w(px(w))
            .flex_none()
            .flex()
            .flex_row()
            .child(
                div()
                    .id(ElementId::NamedInteger("score".into(), id.0 as u64))
                    // The value starts where the column's header does; the button's
                    // padding and border hang out to the left.
                    .ml(px(-9.0))
                    .relative()
                    .h(ui_size(SCORE_TRIGGER_H))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(8.0))
                    .rounded(px(layout::CONTROL_RADIUS))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .group_hover("anime-row", |s| s.border_color(theme.border_strong))
                    .hover(|s| s.bg(wash(0.06)))
                    .cursor_pointer()
                    .text_color(if current > 0 {
                        theme.text
                    } else {
                        theme.text_faint
                    })
                    .when(current > 0 && fmt != ScoreFormat::Point3, |el| {
                        el.child(icon(Icon::Star).size(px(11.0)).text_color(theme.text_muted))
                    })
                    .child(score_text(theme, label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.score_open = if this.score_open == Some(id) {
                            None
                        } else {
                            Some(id)
                        };
                        cx.notify();
                    }))
                    .when(score_open, |el| {
                        let field = score_field(
                            ("score-field", id.0 as usize),
                            fmt,
                            cx.listener(move |this, v: &u8, _, cx| {
                                this.score_open = None;
                                this.state.update(cx, |s, cx| s.set_score(id, *v, cx));
                                cx.notify();
                            }),
                        );
                        let card = popover_card(theme).w(px(110.0)).children(field).child(
                            menu_list(("score-list", id.0 as usize)).children(
                                fmt.choices(Some(current))
                                    .into_iter()
                                    .map(|(v, label, on)| {
                                        select_row(
                                            theme,
                                            score_text(
                                                theme,
                                                if v == 0 {
                                                    "No score".to_string()
                                                } else {
                                                    label
                                                },
                                            ),
                                            on,
                                        )
                                        .id(ElementId::from(SharedString::from(format!(
                                            "score-{}-{v}",
                                            id.0
                                        ))))
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.score_open = None;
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
                            SCORE_TRIGGER_H + 4.0,
                            cx.listener(|this, _, _, cx| {
                                this.score_open = None;
                                cx.notify();
                            }),
                        ))
                    }),
            )
            .into_any_element()
    }

    /// Header right-click menu: move the clicked column, show/hide columns, reset (LIST-02).
    pub(crate) fn render_column_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let position = self.column_menu?;
        let c = self.current_collection(cx)?;
        let theme = Theme::of(cx).clone();
        let layout_now = column_layout(self.state.read(cx), c);
        let mut card = popover_card(&theme).w(px(190.0));
        if let Some(target) = self.column_target {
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
                            this.column_menu = None;
                            this.update_columns(c, true, cx, |l| {
                                columns::move_by(l, target, delta)
                            });
                        })),
                );
            }
            card = card.child(seiton_ui::menu::menu_separator());
        }
        for l in &layout_now {
            let (col, on) = (l.column, l.visible);
            card = card.child(
                seiton_ui::menu::menu_row(&theme, false)
                    .id(ElementId::from(SharedString::from(format!(
                        "colvis-{}",
                        col.id()
                    ))))
                    .child(if on {
                        icon(Icon::Check)
                            .size(px(14.0))
                            .text_color(theme.text)
                            .into_any_element()
                    } else {
                        div().w(px(14.0)).into_any_element()
                    })
                    .child(col.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_columns(c, true, cx, |l| {
                            columns::toggle_visible(l, col);
                            true
                        });
                    })),
            );
        }
        card = card.child(seiton_ui::menu::menu_separator()).child(
            seiton_ui::menu::menu_row(&theme, false)
                .id("colvis-reset")
                .child(div().w(px(14.0)))
                .child("Reset columns")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.column_menu = None;
                    this.update_columns(c, true, cx, |l| {
                        *l = columns::resolve(super::column_set(c), &[]);
                        true
                    });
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
                                this.column_menu = None;
                                cx.notify();
                            }))
                            .child(seiton_ui::frost::frosted(layout::CARD_RADIUS, card)),
                    ),
            )
            .priority(1)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_core::AnimeId;

    #[test]
    fn title_tooltips_list_other_titles_and_notes() {
        let mut a = Anime::new(AnimeId(1));
        a.titles.romaji = "Sousou no Frieren".into();
        a.titles.native = "葬送のフリーレン".into();
        assert_eq!(
            title_tooltip("Sousou no Frieren", &a, None),
            "Sousou no Frieren\n葬送のフリーレン"
        );
        assert_eq!(absolute_time(0), "\u{2013}");
    }
}
