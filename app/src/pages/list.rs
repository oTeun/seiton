//! Anime List page (LIST-01..10): per-group table or cards, sorting, text filter, inline
//! progress/score edits, context menu. Both views are virtualized.

use std::sync::Arc;

use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, InteractiveElement as _, IntoElement as _,
    MouseButton, MouseDownEvent, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px, uniform_list,
};
use seiton_core::format::{format_name, format_season};
use seiton_core::{AnimeId, ListGroup};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{float, popover_card, select_row};
use seiton_ui::tabs::{tab, tab_bar};
use seiton_ui::theme::{Theme, hairline, layout, wash};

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
    Score,
    Average,
    Type,
    Season,
    Updated,
}

impl SortKey {
    pub const ALL: [SortKey; 7] = [
        SortKey::Title,
        SortKey::Progress,
        SortKey::Score,
        SortKey::Average,
        SortKey::Type,
        SortKey::Season,
        SortKey::Updated,
    ];

    pub fn id(self) -> &'static str {
        match self {
            SortKey::Title => "title",
            SortKey::Progress => "progress",
            SortKey::Score => "score",
            SortKey::Average => "average",
            SortKey::Type => "type",
            SortKey::Season => "season",
            SortKey::Updated => "updated",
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
            SortKey::Score => "Score",
            SortKey::Average => "Average",
            SortKey::Type => "Type",
            SortKey::Season => "Season",
            SortKey::Updated => "Last updated",
        }
    }

    /// Taiga's per-column default direction: text ascending, numbers/dates descending.
    pub fn default_ascending(self) -> bool {
        matches!(self, SortKey::Title | SortKey::Type)
    }
}

/// Optional table columns (LIST-02); Title is always shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Progress,
    Score,
    Average,
    Type,
    Season,
    Started,
    Completed,
    Updated,
}

impl Column {
    pub const ALL: [Column; 8] = [
        Column::Progress,
        Column::Score,
        Column::Average,
        Column::Type,
        Column::Season,
        Column::Started,
        Column::Completed,
        Column::Updated,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Column::Progress => "progress",
            Column::Score => "score",
            Column::Average => "average",
            Column::Type => "type",
            Column::Season => "season",
            Column::Started => "started",
            Column::Completed => "completed",
            Column::Updated => "updated",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Column::Progress => "Progress",
            Column::Score => "Score",
            Column::Average => "Average",
            Column::Type => "Type",
            Column::Season => "Season",
            Column::Started => "Started",
            Column::Completed => "Completed",
            Column::Updated => "Last updated",
        }
    }

    fn width(self) -> f32 {
        match self {
            Column::Progress => 170.0,
            Column::Score | Column::Average => 60.0,
            Column::Type => 64.0,
            Column::Season | Column::Started | Column::Completed => 110.0,
            Column::Updated => 96.0,
        }
    }

    fn sort_key(self) -> Option<SortKey> {
        match self {
            Column::Progress => Some(SortKey::Progress),
            Column::Score => Some(SortKey::Score),
            Column::Average => Some(SortKey::Average),
            Column::Type => Some(SortKey::Type),
            Column::Season => Some(SortKey::Season),
            Column::Updated => Some(SortKey::Updated),
            Column::Started | Column::Completed => None,
        }
    }

    fn default_visible(self) -> bool {
        !matches!(self, Column::Average | Column::Started | Column::Completed)
    }
}

/// Visible columns in display order, per the session (defaults for unknown ids).
pub fn visible_columns(state: &AppState) -> Vec<Column> {
    Column::ALL
        .into_iter()
        .filter(|c| {
            state
                .session
                .list
                .columns
                .iter()
                .find(|s| s.id == c.id())
                .map_or(c.default_visible(), |s| s.visible)
        })
        .collect()
}

/// Case-insensitive match on the display title, every AniList title and the user's synonyms
/// (LIST-08).
pub fn matches_filter(state: &AppState, row: &Row, filter: &str) -> bool {
    if filter.is_empty() {
        return true;
    }
    row.title.to_lowercase().contains(filter)
        || row
            .anime
            .all_titles_with_user(state.user.get(&row.anime.id))
            .any(|t| t.to_lowercase().contains(filter))
}

/// Rows of `group`, filtered and sorted per the session.
pub fn visible_rows(state: &AppState, group: ListGroup, filter: &str) -> Vec<Arc<Row>> {
    let key = SortKey::from_id(&state.session.list.sort_column);
    let asc = state.session.list.sort_ascending;
    let mut rows: Vec<Arc<Row>> = state
        .rows_in(group)
        .filter(|r| matches_filter(state, r, filter))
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
            SortKey::Score => a.entry.score.cmp(&b.entry.score),
            SortKey::Average => a.anime.average_score.cmp(&b.anime.average_score),
            SortKey::Type => format_name(a.anime.format).cmp(format_name(b.anime.format)),
            SortKey::Season => a.anime.start_date.cmp(&b.anime.start_date),
            SortKey::Updated => a.entry.updated_at.cmp(&b.entry.updated_at),
        };
        // Secondary: title ascending (v1).
        let ord = if asc { ord } else { ord.reverse() };
        ord.then_with(|| title(a).cmp(&title(b)))
    });
    super::list_library::float_available(state, &mut rows); // LIST-12
    rows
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
        let toolbar = div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(switcher)
            .child(self.sort_select(theme, cx));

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
                    .text_size(px(layout::TEXT_SMALL))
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
                        el.child(float("sort-menu", card, 34.0))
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

    fn row_events(
        el: gpui::Stateful<Div>,
        id: AnimeId,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        el.on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
            this.select(id, cx);
            if ev.click_count() >= 2 {
                this.open_details(id, cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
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
                // LIST-09: middle click plays next (library arrives in M4).
                this.state.update(cx, |s, cx| s.play_next(id, cx));
            }),
        )
    }

    fn table(&mut self, theme: &Theme, rows: Vec<Arc<Row>>, cx: &mut Context<Self>) -> AnyElement {
        let (key, asc) = {
            let l = &self.state.read(cx).session.list;
            (SortKey::from_id(&l.sort_column), l.sort_ascending)
        };
        let columns = visible_columns(self.state.read(cx));
        let header_cell = |k: SortKey, width: Option<f32>, cx: &mut Context<Self>| {
            let active = k == key;
            div()
                .id(ElementId::from(SharedString::from(format!(
                    "col-{}",
                    k.id()
                ))))
                .when_some(width, |el, w| el.w(px(w)).flex_none())
                .when(width.is_none(), |el| el.flex_1().min_w_0())
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .cursor_pointer()
                .text_color(if active { theme.text } else { theme.text_faint })
                .hover(|s| s.text_color(theme.text_muted))
                .child(k.label())
                .when(active, |el| {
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
                .on_click(cx.listener(move |this, _, _, cx| this.set_sort(k, cx)))
        };
        let header = div()
            .flex_none()
            .h(px(30.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.0))
            .px(px(12.0))
            .border_b_1()
            .border_color(hairline(0.08))
            .text_size(px(layout::TEXT_SMALL))
            .id("table-header")
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.pages.column_menu = Some(ev.position);
                    cx.notify();
                }),
            )
            .child(header_cell(SortKey::Title, None, cx))
            .children(columns.iter().map(|c| {
                match c.sort_key() {
                    Some(k) => header_cell(k, Some(c.width()), cx).into_any_element(),
                    None => div()
                        .w(px(c.width()))
                        .flex_none()
                        .text_color(theme.text_faint)
                        .child(c.label())
                        .into_any_element(),
                }
            }));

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
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().child(list))
            .into_any_element()
    }

    fn table_row(
        &mut self,
        theme: &Theme,
        row: &Arc<Row>,
        columns: &[Column],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.anime.id;
        let selected = self.selected == Some(id);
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

        let progress = div()
            .w(px(170.0))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(super::list_library::library_progress_bar(theme, state, row)) // LIST-11
            .child(
                div()
                    .w(px(52.0))
                    .text_size(px(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(progress_text),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(2.0))
                    .opacity(if selected { 1.0 } else { 0.0 })
                    .group_hover("anime-row", |s| s.opacity(1.0))
                    .child(step(Icon::Minus, -1, cx))
                    .child(step(Icon::Plus, 1, cx)),
            );

        let score_label = fmt.format_or(row.entry.score, "-");
        let score = div()
            .id(ElementId::from(SharedString::from(format!(
                "score-{}",
                id.0
            ))))
            .relative()
            .w(px(60.0))
            .flex_none()
            .cursor_pointer()
            .text_color(if row.entry.score > 0 {
                theme.text
            } else {
                theme.text_faint
            })
            .hover(|s| s.text_color(theme.text))
            .child(score_label)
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
                let card = popover_card(theme).w(px(96.0)).max_h(px(320.0)).children(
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
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.pages.score_open = None;
                            this.state.update(cx, |s, cx| s.set_score(id, v, cx));
                        }))
                    }),
                );
                el.child(float(("score-menu", id.0 as usize), card, 22.0))
            });

        let el = div()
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
            .text_size(px(layout::TEXT_BODY))
            .when(selected, |el| el.bg(theme.selected_bg()))
            .when(!selected && highlight, |el| {
                el.bg(super::list_library::highlight_bg(theme)) // LIST-12
            })
            .when(!selected, |el| el.hover(|s| s.bg(wash(0.04))))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().truncate().child(row.title.clone()))
                    .when(rewatch, |el| {
                        el.child(seiton_ui::badge::badge(theme, "Rewatching"))
                    }),
            );
        let mut progress = Some(progress);
        let mut score = Some(score);
        let mut el = el;
        for c in columns {
            let text = |t: String| {
                div()
                    .w(px(c.width()))
                    .flex_none()
                    .truncate()
                    .text_color(theme.text_muted)
                    .child(t)
                    .into_any_element()
            };
            let cell = match c {
                Column::Progress => progress.take().map(|p| p.into_any_element()),
                Column::Score => score.take().map(|s| s.into_any_element()),
                Column::Average => Some(text(seiton_core::score::format_average(
                    row.anime.average_score,
                    "-",
                ))),
                Column::Type => Some(text(format_name(row.anime.format).to_string())),
                Column::Season => Some(text(format_season(&row.anime.season_info(), "-"))),
                Column::Started => Some(text(row.entry.started_at.display("-"))),
                Column::Completed => Some(text(row.entry.completed_at.display("-"))),
                Column::Updated => Some(text(seiton_core::format::format_relative_time(
                    row.entry.updated_at,
                    now,
                    "-",
                ))),
            };
            if let Some(cell) = cell {
                el = el.child(cell);
            }
        }
        Self::row_events(el, id, cx).into_any_element()
    }

    /// Header right-click menu: show/hide columns, reset (LIST-02).
    pub(crate) fn render_column_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let position = self.pages.column_menu?;
        let theme = Theme::of(cx).clone();
        let visible = visible_columns(self.state.read(cx));
        let mut card = popover_card(&theme).w(px(190.0));
        for c in Column::ALL {
            let on = visible.contains(&c);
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
                        this.state.update(cx, |s, cx| {
                            let cols = &mut s.session.list.columns;
                            match cols.iter_mut().find(|x| x.id == c.id()) {
                                Some(x) => x.visible = !on,
                                None => cols.push(seiton_store::settings::ColumnState {
                                    id: c.id().into(),
                                    width: 0,
                                    visible: !on,
                                }),
                            }
                            s.save_session();
                            cx.notify();
                        })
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
        let selected = self.selected == Some(id);
        let source = self.poster_of(&row.anime, cx);
        let el = div()
            .id(ElementId::from(SharedString::from(format!(
                "card-{}",
                id.0
            ))))
            .rounded(px(8.0))
            .cursor_pointer()
            .when(selected, |el| el.bg(theme.selected_bg()))
            .child(card(
                theme,
                ElementId::from(SharedString::from(format!("poster-{}", id.0))),
                source,
                CARD_W,
                row.title.clone(),
                caption(row),
            ));
        Self::row_events(el, id, cx).into_any_element()
    }
}
