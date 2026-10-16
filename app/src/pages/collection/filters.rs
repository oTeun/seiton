//! The collection view's filter bar and toolbar (#111, SRCH-01/02/04, SEAS-03): a pill per
//! filter the source supports, each removable, and Clear all; then the text and match count,
//! sort with its direction, group-by, columns (table mode), the view switch and More.
//! Esc on an open filter menu clears that filter (SRCH-02).

use gpui::{
    AppContext as _, Context, Div, ElementId, Entity, InteractiveElement as _, MouseButton,
    MouseDownEvent, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_core::format::{format_name, season_name};
use seiton_core::query::{AnimeQuery, GENRES, GroupBy, ListScope, QueryField, Sort};
use seiton_core::{AiringStatus, ListGroup, MediaFormat, SeasonName};
use seiton_store::settings::ViewMode;
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{
    float, menu_heading, menu_list, menu_row, menu_separator, popover_card, select_row,
};
use seiton_ui::theme::{Theme, hairline, ink, layout, wash};
use seiton_ui::typography::ui_size;

use super::{PAGE_X, caps, modes};
use crate::pages::anime_item::Collection;
use crate::shell::Shell;

const FORMATS: [MediaFormat; 7] = [
    MediaFormat::Tv,
    MediaFormat::TvShort,
    MediaFormat::Movie,
    MediaFormat::Ova,
    MediaFormat::Ona,
    MediaFormat::Special,
    MediaFormat::Music,
];
const STATUSES: [(AiringStatus, &str); 3] = [
    (AiringStatus::Releasing, "Airing"),
    (AiringStatus::Finished, "Finished"),
    (AiringStatus::NotYetReleased, "Not yet aired"),
];
/// The Season menu's tiles with their months.
const SEASON_MONTHS: [(SeasonName, &str); 4] = [
    (SeasonName::Winter, "Jan - Mar"),
    (SeasonName::Spring, "Apr - Jun"),
    (SeasonName::Summer, "Jul - Sep"),
    (SeasonName::Fall, "Oct - Dec"),
];
const MIN_SCORES: [u8; 8] = [90, 85, 80, 75, 70, 60, 50, 40];

/// Quiet toolbar button: muted text, resting outline (#116), hover wash; `open` keeps the
/// wash while its menu shows.
pub(crate) fn tool_button(theme: &Theme, open: bool) -> Div {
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
        .border_1()
        .border_color(theme.border_strong)
        .text_size(ui_size(layout::TEXT_SMALL))
        .cursor_pointer()
        .text_color(if open { text } else { theme.text_muted })
        .when(open, |el| el.bg(wash(0.06)))
        .hover(move |s| s.bg(wash(0.06)).text_color(text))
}

/// Comma-separated tags, trimmed, without blanks or case-insensitive duplicates.
pub(crate) fn parse_tags(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in text.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(t)) {
            out.push(t.to_string());
        }
    }
    out
}

/// "Action", or "Action +2" when more are picked.
fn first_and_more(values: &[String]) -> Option<String> {
    let first = values.first()?;
    Some(match values.len() {
        1 => first.clone(),
        n => format!("{first} +{}", n - 1),
    })
}

/// The pill a menu key belongs to.
fn field_of(key: &str) -> Option<QueryField> {
    Some(match key {
        "f-list" => QueryField::List,
        "f-format" => QueryField::Format,
        "f-season" => QueryField::Season,
        "f-status" => QueryField::Status,
        "f-genre" => QueryField::Genre,
        "f-tag" => QueryField::Tag,
        "f-score" => QueryField::MinScore,
        _ => return None,
    })
}

/// The tags field of the Tags pill: Enter adds the tags to the current collection's query.
pub(crate) fn tag_field(window: &mut Window, cx: &mut Context<Shell>) -> Entity<InputState> {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("Tags, comma separated"));
    cx.subscribe_in(
        &input,
        window,
        |this, input, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                let tags = parse_tags(&input.read(cx).value());
                let Some(c) = this.current_collection(cx) else {
                    return;
                };
                input.update(cx, |i, cx| i.set_value("", window, cx));
                this.update_query(c, cx, |q| {
                    for t in tags {
                        if !q.tags.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
                            q.tags.push(t);
                        }
                    }
                });
            }
        },
    )
    .detach();
    input
}

/// A filter pill: a set filter is filled, shows its value and has a clear button; an unset
/// one is a quiet label with a chevron. The caller mounts the popover when `open`.
fn pill(
    theme: &Theme,
    key: &'static str,
    label: &'static str,
    value: Option<String>,
    open: bool,
    cx: &mut Context<Shell>,
) -> Div {
    let on = value.is_some();
    let trigger = div()
        .h(px(28.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .pl(px(11.0))
        .pr(px(if on { 4.0 } else { 10.0 }))
        .cursor_pointer()
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.text_muted)
        .child(label)
        .map(|el| match value {
            Some(v) => el.child(
                div()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(v),
            ),
            None => el.child(
                icon(Icon::ChevronDown)
                    .size(px(12.0))
                    .text_color(theme.text_faint),
            ),
        })
        .id(ElementId::from(SharedString::from(format!("pill-{key}"))))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.select_open = if this.select_open == Some(key) {
                None
            } else {
                Some(key)
            };
            cx.notify();
        }));
    pill_frame(theme, on, open).child(trigger).when(on, |el| {
        el.child(
            pill_clear(theme, key).on_click(cx.listener(move |this, _, _, cx| {
                this.select_open = None;
                this.clear_filter_menu(key, cx);
            })),
        )
    })
}

fn pill_frame(theme: &Theme, on: bool, open: bool) -> Div {
    let fill = if on {
        theme
            .accent
            .opacity(if theme.is_dark() { 0.14 } else { 0.09 })
    } else {
        ink(0.04)
    };
    let border = if on {
        theme.accent.opacity(0.45)
    } else if open {
        theme.border_strong
    } else {
        theme.border.opacity(0.0)
    };
    div()
        .relative()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .rounded_full()
        .border_1()
        .border_color(border)
        .bg(fill)
}

fn pill_clear(theme: &Theme, key: &str) -> gpui::Stateful<Div> {
    div()
        .mr(px(4.0))
        .size(px(20.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .hover(|s| s.bg(wash(0.10)))
        .child(
            icon(Icon::Close)
                .size(px(10.0))
                .text_color(theme.text_muted),
        )
        .id(ElementId::from(SharedString::from(format!(
            "pill-{key}-clear"
        ))))
        .tooltip(text_tooltip("Remove filter"))
}

/// The last line of a filter menu.
fn esc_hint(theme: &Theme) -> Div {
    div()
        .px(px(8.0))
        .pt(px(4.0))
        .pb(px(2.0))
        .text_size(ui_size(layout::TEXT_TINY))
        .text_color(theme.text_faint)
        .child("Esc clears this filter")
}

/// A season choice in the Season menu: name and months.
fn season_tile(theme: &Theme, title: &str, months: &str, selected: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(1.0))
        .p(px(10.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(if selected {
            theme.accent.opacity(0.45)
        } else {
            theme.border
        })
        .cursor_pointer()
        .when(selected, |el| {
            el.bg(theme
                .accent
                .opacity(if theme.is_dark() { 0.14 } else { 0.09 }))
        })
        .when(!selected, |el| el.hover(|s| s.bg(wash(0.06))))
        .child(
            div()
                .text_size(ui_size(layout::TEXT_BODY))
                .text_color(theme.text)
                .child(SharedString::from(title.to_string())),
        )
        .child(
            div()
                .text_size(ui_size(layout::TEXT_TINY))
                .text_color(theme.text_faint)
                .child(SharedString::from(months.to_string())),
        )
}

/// A segmented switch track.
fn seg_track(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_none()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(8.0))
        .bg(ink(0.04))
        .border_1()
        .border_color(theme.border_strong)
}

impl Shell {
    /// Esc with a filter's menu open (or the pill's clear button) clears that filter
    /// (SRCH-02). Returns whether `key` was a collection menu.
    pub(crate) fn clear_filter_menu(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(c) = self.current_collection(cx) else {
            return false;
        };
        match field_of(key) {
            Some(field) => {
                self.update_query(c, cx, |q| q.clear(field));
                true
            }
            None => key.starts_with("c-"),
        }
    }

    /// Filter bar, then the text, count and the view controls.
    pub(crate) fn collection_toolbar(
        &mut self,
        c: Collection,
        theme: &Theme,
        view: ViewMode,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let pills = self.filter_pills(c, theme, cx);
        let query = self.collection_query(c, cx);
        let (shown, total) = self.collection_counts(c);
        let text = query.text.trim().to_string();
        let filtered = !text.is_empty() || query.has_filters();
        let text_chip = (!text.is_empty()).then(|| {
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
                .child(div().truncate().child(format!("\u{201c}{text}\u{201d}")))
                .child(
                    icon_button(theme, Icon::Close, true)
                        .size(px(16.0))
                        .rounded_full()
                        .id("collection-text-clear")
                        .tooltip(text_tooltip("Clear (Esc)"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.clear_search_box(window, cx);
                        })),
                )
        });
        let count = (filtered && total > 0 && c != Collection::Search).then(|| {
            div()
                .flex_none()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .child(format!("{shown} of {total} match"))
        });
        let columns_open = self.pages.column_menu.is_some();
        let columns_button = (view == ViewMode::Table).then(|| {
            tool_button(theme, columns_open)
                .id("collection-columns")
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
            .flex_col()
            .gap(px(12.0))
            .px(px(PAGE_X))
            .pt(px(18.0))
            .pb(px(14.0))
            .child(pills)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .children(text_chip)
                            .children(count),
                    )
                    .child(self.sort_select(c, theme, cx))
                    .child(self.group_select(c, theme, cx))
                    .children(columns_button)
                    .child(self.view_switch(c, theme, view, cx))
                    .child(div().w(px(1.0)).h(px(18.0)).bg(hairline(0.08)))
                    .child(self.collection_more_menu(c, theme, cx)),
            )
    }

    /// One pill per supported filter, then Clear all.
    fn filter_pills(&mut self, c: Collection, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let caps = caps(c);
        let q = self.collection_query(c, cx);
        let mut bar = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0));
        if caps.supports(QueryField::List) {
            let mut options = vec![
                (ListScope::InList, "On my list".to_string()),
                (ListScope::NotInList, "Not on my list".to_string()),
            ];
            options.extend(
                ListGroup::ALL
                    .into_iter()
                    .map(|g| (ListScope::Status(g), g.name().to_string())),
            );
            bar = bar.child(self.option_pill(
                c,
                theme,
                "f-list",
                "My list",
                options,
                q.list,
                |q, v| q.list = v,
                cx,
            ));
        }
        if caps.supports(QueryField::Season) {
            bar = bar.child(self.season_pill(c, theme, &q, cx));
        }
        if caps.supports(QueryField::Format) {
            bar = bar.child(
                self.option_pill(
                    c,
                    theme,
                    "f-format",
                    "Type",
                    FORMATS
                        .iter()
                        .map(|f| (*f, format_name(Some(*f)).to_string()))
                        .collect(),
                    q.format,
                    |q, v| q.format = v,
                    cx,
                ),
            );
        }
        if caps.supports(QueryField::Status) {
            bar = bar.child(self.option_pill(
                c,
                theme,
                "f-status",
                "Airing",
                STATUSES.iter().map(|(s, l)| (*s, l.to_string())).collect(),
                q.status,
                |q, v| q.status = v,
                cx,
            ));
        }
        if caps.supports(QueryField::Genre) {
            bar = bar.child(self.genre_pill(c, theme, &q, cx));
        }
        if caps.supports(QueryField::Tag) {
            bar = bar.child(self.tag_pill(c, theme, &q, cx));
        }
        if caps.supports(QueryField::MinScore) {
            bar = bar.child(
                self.option_pill(
                    c,
                    theme,
                    "f-score",
                    "Score",
                    MIN_SCORES
                        .iter()
                        .map(|m| (*m, format!("{m}% or higher")))
                        .collect(),
                    q.min_score,
                    |q, v| q.min_score = v,
                    cx,
                ),
            );
        }
        if caps.supports(QueryField::OnDisk) {
            bar = bar.child(self.toggle_pill(
                c,
                theme,
                "f-disk",
                "Next episode on disk",
                q.on_disk,
                |q| q.on_disk = !q.on_disk,
                cx,
            ));
        }
        if caps.supports(QueryField::Adult) {
            bar = bar.child(self.toggle_pill(
                c,
                theme,
                "f-adult",
                "Adult titles",
                q.adult,
                |q| q.adult = !q.adult,
                cx,
            ));
        }
        let any = !q.removable(&caps).is_empty() || q.adult;
        bar.when(any, |el| {
            el.child(div().w(px(1.0)).h(px(18.0)).mx(px(4.0)).bg(theme.border))
                .child(
                    btn_ghost(theme, "Clear all")
                        .id("collection-clear-filters")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_query(c, cx, AnimeQuery::clear_filters);
                        })),
                )
        })
    }

    /// A single-choice filter pill: "Any" plus the options.
    #[allow(clippy::too_many_arguments)] // one pill = trigger + options + setter
    fn option_pill<T: Clone + PartialEq + 'static>(
        &mut self,
        c: Collection,
        theme: &Theme,
        key: &'static str,
        label: &'static str,
        options: Vec<(T, String)>,
        current: Option<T>,
        set: fn(&mut AnimeQuery, Option<T>),
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.select_open == Some(key);
        let value = current
            .as_ref()
            .and_then(|v| options.iter().find(|(o, _)| o == v).map(|(_, l)| l.clone()));
        pill(theme, key, label, value, open, cx).when(open, |el| {
            let mut list = menu_list(ElementId::from(SharedString::from(format!("{key}-list"))))
                .child(
                    select_row(
                        theme,
                        format!("Any {}", label.to_lowercase()),
                        current.is_none(),
                    )
                    .id(ElementId::from(SharedString::from(format!("{key}-any"))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_open = None;
                        this.update_query(c, cx, |q| set(q, None));
                    })),
                );
            for (i, (v, l)) in options.into_iter().enumerate() {
                let selected = current.as_ref() == Some(&v);
                list = list.child(
                    select_row(theme, l, selected)
                        .id(ElementId::from(SharedString::from(format!("{key}-{i}"))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_open = None;
                            let v = v.clone();
                            this.update_query(c, cx, move |q| set(q, Some(v)));
                        })),
                );
            }
            let card = popover_card(theme)
                .min_w(px(180.0))
                .child(list)
                .child(esc_hint(theme));
            el.child(float(
                ElementId::from(SharedString::from(format!("{key}-menu"))),
                card,
                34.0,
                Shell::dismiss_select(cx),
            ))
        })
    }

    /// A filter without a menu: a click switches it.
    #[allow(clippy::too_many_arguments)] // one pill = label + state + toggle
    fn toggle_pill(
        &mut self,
        c: Collection,
        theme: &Theme,
        key: &'static str,
        label: &'static str,
        on: bool,
        toggle: fn(&mut AnimeQuery),
        cx: &mut Context<Self>,
    ) -> Div {
        pill_frame(theme, on, false).child(
            div()
                .id(key)
                .h(px(28.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px(px(11.0))
                .cursor_pointer()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(if on { theme.text } else { theme.text_muted })
                .when(on, |el| {
                    el.child(icon(Icon::Check).size(px(12.0)).text_color(theme.text))
                })
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.update_query(c, cx, toggle);
                })),
        )
    }

    /// Year and season in one pill: a year list beside the four seasons (SRCH-02).
    fn season_pill(
        &mut self,
        c: Collection,
        theme: &Theme,
        q: &AnimeQuery,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = "f-season";
        let open = self.select_open == Some(key);
        let (year, season) = (q.year, q.season);
        let value = match (season, year) {
            (Some(s), Some(y)) => Some(format!("{} {y}", season_name(Some(s)))),
            (Some(s), None) => Some(season_name(Some(s)).to_string()),
            (None, Some(y)) => Some(y.to_string()),
            (None, None) => None,
        };
        let this_year = chrono::Datelike::year(&chrono::Local::now()) as u16;
        pill(theme, key, "Season", value, open, cx).when(open, |el| {
            let mut years = menu_list("when-years").w(px(92.0)).max_h(px(236.0)).child(
                select_row(theme, "Any year", year.is_none())
                    .id("when-year-any")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_query(c, cx, |q| q.year = None);
                    })),
            );
            for y in (1940..=this_year + 1).rev() {
                years = years.child(
                    select_row(theme, y.to_string(), year == Some(y))
                        .id(ElementId::NamedInteger("when-year".into(), y as u64))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_query(c, cx, |q| q.year = Some(y));
                        })),
                );
            }
            let mut seasons = div()
                .w(px(200.0))
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(6.0));
            for (i, (s, months)) in SEASON_MONTHS.iter().enumerate() {
                let s = *s;
                seasons = seasons.child(
                    season_tile(theme, season_name(Some(s)), months, season == Some(s))
                        .w(px(97.0))
                        .id(ElementId::NamedInteger("when-season".into(), i as u64))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_open = None;
                            this.update_query(c, cx, |q| q.season = Some(s));
                        })),
                );
            }
            seasons = seasons.child(
                season_tile(theme, "Whole year", "Any season", season.is_none())
                    .w_full()
                    .id("when-season-any")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_open = None;
                        this.update_query(c, cx, |q| q.season = None);
                    })),
            );
            let card = popover_card(theme)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(years)
                        .child(div().w(px(1.0)).bg(theme.border))
                        .child(seasons),
                )
                .child(esc_hint(theme));
            el.child(float(
                "f-season-menu",
                card,
                34.0,
                Shell::dismiss_select(cx),
            ))
        })
    }

    /// Genres, several at once (every one must match); the menu stays open.
    fn genre_pill(
        &mut self,
        c: Collection,
        theme: &Theme,
        q: &AnimeQuery,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = "f-genre";
        let open = self.select_open == Some(key);
        let picked = q.genres.clone();
        pill(theme, key, "Genre", first_and_more(&picked), open, cx).when(open, |el| {
            let mut grid = div()
                .w(px(394.0))
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(2.0));
            for (i, g) in GENRES.iter().enumerate() {
                let on = picked.iter().any(|p| p.eq_ignore_ascii_case(g));
                grid = grid.child(
                    select_row(theme, *g, on)
                        .w(px(130.0))
                        .id(ElementId::NamedInteger("f-genre".into(), i as u64))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_query(c, cx, |q| {
                                if q.genres.iter().any(|x| x.eq_ignore_ascii_case(g)) {
                                    q.clear_genre(g);
                                } else {
                                    q.genres.push(g.to_string());
                                }
                            });
                        })),
                );
            }
            let card = popover_card(theme)
                .child(menu_heading(theme, "Every picked genre must match"))
                .child(grid)
                .child(esc_hint(theme));
            el.child(float("f-genre-menu", card, 34.0, Shell::dismiss_select(cx)))
        })
    }

    /// Tags: the field adds them, each picked tag has its own remove button.
    fn tag_pill(
        &mut self,
        c: Collection,
        theme: &Theme,
        q: &AnimeQuery,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = "f-tag";
        let open = self.select_open == Some(key);
        let tags = q.tags.clone();
        let input = self.pages.tag_input.clone();
        pill(theme, key, "Tags", first_and_more(&tags), open, cx).when(open, |el| {
            let mut chips = div().flex().flex_row().flex_wrap().gap(px(6.0));
            for (i, t) in tags.iter().enumerate() {
                let name = t.clone();
                chips = chips.child(
                    btn_ghost(theme, t.clone())
                        .id(ElementId::NamedInteger("f-tag-drop".into(), i as u64))
                        .gap(px(6.0))
                        .child(
                            icon(Icon::Close)
                                .size(px(10.0))
                                .text_color(theme.text_muted),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let name = name.clone();
                            this.update_query(c, cx, move |q| q.clear_tag(&name));
                        })),
                );
            }
            let card = popover_card(theme)
                .w(px(280.0))
                .p(px(12.0))
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_faint)
                        .child("Tags, comma separated. Enter adds them."),
                )
                .child(seiton_ui::input::search_field(theme, &input))
                .when(!tags.is_empty(), |el| el.child(chips))
                .child(esc_hint(theme));
            el.child(float("f-tag-menu", card, 34.0, Shell::dismiss_select(cx)))
        })
    }

    /// Sort (LIST-03, SRCH-02): the key and its direction; the menu also flips direction.
    fn sort_select(&mut self, c: Collection, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let sort = self.sort_in_force(c);
        let has_text = !self.collection_query(c, cx).free_text().is_empty();
        let options = caps(c).sort_options(has_text);
        let key = "c-sort";
        let open = self.select_open == Some(key);
        let chevron = if sort.ascending {
            Icon::ChevronUp
        } else {
            Icon::ChevronDown
        };
        div()
            .relative()
            .child(
                tool_button(theme, open)
                    .id("sort-trigger")
                    .child(div().text_color(theme.text_faint).child("Sort"))
                    .child(
                        div()
                            .text_color(theme.text)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(sort.key.label()),
                    )
                    .when(sort.key != seiton_core::query::SortKey::Relevance, |el| {
                        el.child(icon(chevron).size(px(12.0)))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_open = if this.select_open == Some(key) {
                            None
                        } else {
                            Some(key)
                        };
                        cx.notify();
                    })),
            )
            .when(open, |el| {
                let card = popover_card(theme)
                    .w(px(200.0))
                    .child(menu_heading(theme, "Sort by"))
                    .children(options.into_iter().map(|k| {
                        select_row(theme, k.label(), k == sort.key)
                            .id(ElementId::from(SharedString::from(format!(
                                "sort-{}",
                                k.id()
                            ))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_open = None;
                                if k != sort.key {
                                    this.update_query(c, cx, |q| q.sort = Sort::by(k));
                                } else {
                                    cx.notify();
                                }
                            }))
                    }))
                    .when(sort.key != seiton_core::query::SortKey::Relevance, |el| {
                        el.child(menu_separator()).child(
                            menu_row(theme, false)
                                .id("sort-direction")
                                .child(
                                    icon(if sort.ascending {
                                        Icon::ChevronDown
                                    } else {
                                        Icon::ChevronUp
                                    })
                                    .size(px(14.0))
                                    .text_color(theme.text_muted),
                                )
                                .child(if sort.ascending {
                                    "Descending"
                                } else {
                                    "Ascending"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_open = None;
                                    this.update_query(c, cx, |q| {
                                        q.sort = Sort::new(sort.key, !sort.ascending)
                                    });
                                })),
                        )
                    });
                el.child(float("sort-menu", card, 34.0, Shell::dismiss_select(cx)))
            })
    }

    /// Group-by (SEAS-03), on every collection.
    fn group_select(&mut self, c: Collection, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let current = self.pages.views.get(c).group_by;
        let key = "c-group";
        let open = self.select_open == Some(key);
        div()
            .relative()
            .child(
                tool_button(theme, open)
                    .id("group-trigger")
                    .child(div().text_color(theme.text_faint).child("Group"))
                    .child(
                        div()
                            .text_color(theme.text)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(current.map_or("None", GroupBy::label)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_open = if this.select_open == Some(key) {
                            None
                        } else {
                            Some(key)
                        };
                        cx.notify();
                    })),
            )
            .when(open, |el| {
                let mut card = popover_card(theme)
                    .w(px(170.0))
                    .child(menu_heading(theme, "Group by"))
                    .child(
                        select_row(theme, "None", current.is_none())
                            .id("group-none")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_open = None;
                                this.set_group_by(c, None, cx);
                            })),
                    );
                for g in GroupBy::ALL {
                    // The list's tabs already split it by status.
                    if c == Collection::List && g == GroupBy::ListStatus {
                        continue;
                    }
                    card = card.child(
                        select_row(theme, g.label(), current == Some(g))
                            .id(ElementId::from(SharedString::from(format!(
                                "group-{}",
                                g.id()
                            ))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_open = None;
                                this.set_group_by(c, Some(g), cx);
                            })),
                    );
                }
                el.child(float("group-menu", card, 34.0, Shell::dismiss_select(cx)))
            })
    }

    /// The view switch: the modes `c` offers (#111).
    fn view_switch(
        &mut self,
        c: Collection,
        theme: &Theme,
        view: ViewMode,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut track = seg_track(theme);
        for &mode in modes(c) {
            let (id, glyph, label) = match mode {
                ViewMode::Cards => ("view-cards", Icon::Grid, "Cards"),
                ViewMode::Table => ("view-table", Icon::List, "Table"),
                ViewMode::Details => ("view-details", Icon::Info, "Details"),
            };
            let active = mode == view;
            let text = theme.text;
            track = track.child(
                div()
                    .id(id)
                    .w(px(28.0))
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .text_color(if active { text } else { theme.text_faint })
                    .when(active, |el| el.bg(theme.surface_raised).shadow_sm())
                    .hover(move |s| s.text_color(text))
                    .child(icon(glyph).size(px(14.0)))
                    .tooltip(text_tooltip(label))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_view(c, mode, cx))),
            );
        }
        track
    }

    /// More: export (the list), select all and invert.
    fn collection_more_menu(
        &mut self,
        c: Collection,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = "c-more";
        let open = self.select_open == Some(key);
        div()
            .relative()
            .child(
                icon_button(theme, Icon::More, true)
                    .id("collection-more")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_open = if this.select_open == Some(key) {
                            None
                        } else {
                            Some(key)
                        };
                        cx.notify();
                    })),
            )
            .when(open, |el| {
                let item = |key: &'static str, label: &'static str| {
                    menu_row(theme, false).id(key).child(label)
                };
                let mut card = popover_card(theme).w(px(240.0));
                if c == Collection::List {
                    card = card
                        .child(
                            item("more-export", "Export as Markdown...")
                                .on_click(cx.listener(|this, _, _, cx| this.export_markdown(cx))),
                        )
                        .child(menu_separator());
                }
                card = card
                    .child(item("more-select-all", "Select all").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.select_open = None;
                            this.select_all(cx);
                        },
                    )))
                    .child(
                        item("more-invert", "Invert selection").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.select_open = None;
                                this.invert_selection(cx);
                            },
                        )),
                    );
                el.child(float(
                    "collection-more-menu",
                    card,
                    34.0,
                    Shell::dismiss_select(cx),
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_and_labels() {
        assert_eq!(
            parse_tags(" Isekai, ,elf,ISEKAI ,Time Skip"),
            vec!["Isekai", "elf", "Time Skip"]
        );
        assert!(parse_tags("  ").is_empty());
        assert_eq!(first_and_more(&[]), None);
        assert_eq!(
            first_and_more(&["Action".into()]).as_deref(),
            Some("Action")
        );
        assert_eq!(
            first_and_more(&["Action".into(), "Drama".into(), "Mecha".into()]).as_deref(),
            Some("Action +2")
        );
        assert_eq!(field_of("f-genre"), Some(QueryField::Genre));
        assert_eq!(field_of("c-sort"), None);
    }
}
