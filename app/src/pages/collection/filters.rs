//! The collection view's filter bar and toolbar (#111, SRCH-01/02/04, SEAS-03): a pill per
//! filter the source supports, each removable, and Clear all; then the text and match count,
//! sort with its direction, group-by, columns (table mode), the view switch and More.
//! Esc on an open filter menu only closes it; the pill's x clears it (SRCH-02, #238).

use gpui::{
    AnyElement, AppContext as _, Context, Div, ElementId, Entity, InteractiveElement as _,
    MouseButton, MouseDownEvent, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_core::format::{format_name, season_name};
use seiton_core::query::{AnimeQuery, GENRES, GroupBy, ListScope, QueryField, Sort};
use seiton_core::{AiringStatus, ListGroup, MediaFormat, SeasonName};
use seiton_store::settings::ViewMode;
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::dialog::{menu_tooltip, text_tooltip};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{
    float, menu_heading, menu_list, menu_row, menu_separator, popover_card, select_row,
};
use seiton_ui::tabs::{segment_icon, segment_track};
use seiton_ui::theme::{Theme, hairline, ink, layout, wash};
use seiton_ui::typography::ui_size;

use super::page::CollectionPage;
use super::{PAGE_X, caps, effective_group_by, modes};
use crate::nav::{ListTab, Page};
use crate::pages::anime_item::{Collection, ItemHost as _};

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
    (SeasonName::Winter, "Jan\u{2013}Mar"),
    (SeasonName::Spring, "Apr\u{2013}Jun"),
    (SeasonName::Summer, "Jul\u{2013}Sep"),
    (SeasonName::Fall, "Oct\u{2013}Dec"),
];
const MIN_SCORES: [u8; 8] = [90, 85, 80, 75, 70, 60, 50, 40];
/// Width of one column of the Genre menu.
const GENRE_COL_W: f32 = 132.0;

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
        // The shared control height (#348), so the toolbar row shares one centre line.
        .h(ui_size(layout::CONTROL_H))
        .px(px(9.0))
        .rounded(px(layout::CONTROL_RADIUS))
        .border_1()
        .border_color(theme.border_strong)
        .text_size(ui_size(layout::TEXT_SMALL))
        .cursor_pointer()
        .text_color(if open { text } else { theme.text_muted })
        .when(open, |el| el.bg(wash(0.06)))
        .hover(move |s| s.bg(wash(0.06)).text_color(text))
}

fn list_button(theme: &Theme, selected: bool) -> Div {
    seiton_ui::focus::control(tool_button(theme, selected), theme)
        .rounded(px(layout::CONTROL_RADIUS))
        .font_weight(gpui::FontWeight::MEDIUM)
        .bg(theme.bg.opacity(0.62))
        .when(selected, |el| {
            el.border_color(theme.accent)
                .text_color(theme.accent)
                .bg(theme.accent.opacity(0.14))
        })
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

/// The "no filter" row of a single-choice pill: "All anime" for My list, otherwise "Any".
fn any_label(key: &str) -> &'static str {
    match key {
        "f-list" => "All anime",
        _ => "Any",
    }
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
pub(crate) fn tag_field(
    window: &mut Window,
    cx: &mut Context<CollectionPage>,
) -> Entity<InputState> {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("Tag, press Enter"));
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
    cx: &mut Context<CollectionPage>,
) -> Div {
    let on = value.is_some();
    let text = theme.text;
    let trigger = div()
        .h_full()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .pl(px(11.0))
        .pr(px(if on { 4.0 } else { 10.0 }))
        .cursor_pointer()
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(if open { text } else { theme.text_muted })
        .hover(move |s| s.text_color(text))
        .when(!label.is_empty(), |el| el.child(label))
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
    pill_frame(theme, on)
        .when(!on, |el| el.hover(|s| s.bg(ink(0.08))))
        .when(open && !on, |el| el.bg(ink(0.08)))
        .child(trigger)
        .when(on, |el| {
            el.child(
                pill_clear(theme, key).on_click(cx.listener(move |this, _, _, cx| {
                    this.select_open = None;
                    this.clear_filter_menu(key, cx);
                })),
            )
        })
}

fn pill_frame(theme: &Theme, on: bool) -> Div {
    let fill = if on {
        theme
            .accent
            .opacity(if theme.is_dark() { 0.14 } else { 0.09 })
    } else {
        ink(0.04)
    };
    // Only a set filter gets an outline; an open menu is marked by the brighter fill.
    let border = if on {
        theme.accent.opacity(0.45)
    } else {
        theme.border.opacity(0.0)
    };
    div()
        .relative()
        .flex_none()
        .h(ui_size(layout::CONTROL_H))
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
        .tooltip(text_tooltip("Clear"))
}

/// The shared shape of a Season and Genre menu choice: a filled tile with no outline, so a
/// grid of them reads as shapes, not a mesh of lines. Picked tiles fill with the accent.
fn choice_tile(theme: &Theme, selected: bool) -> Div {
    let picked = theme
        .accent
        .opacity(if theme.is_dark() { 0.22 } else { 0.14 });
    div()
        .rounded(px(layout::CONTROL_RADIUS))
        .cursor_pointer()
        .text_color(theme.text)
        .bg(if selected { picked } else { ink(0.045) })
        .when(!selected, |el| el.hover(|s| s.bg(wash(0.09))))
}

/// A season choice in the Season menu: name and months.
fn season_tile(theme: &Theme, title: &str, months: &str, selected: bool) -> Div {
    choice_tile(theme, selected)
        .flex()
        .flex_col()
        .gap(px(1.0))
        .p(px(10.0))
        .child(
            div()
                .text_size(ui_size(layout::TEXT_BODY))
                .child(SharedString::from(title.to_string())),
        )
        .child(
            div()
                .text_size(ui_size(layout::TEXT_TINY))
                .text_color(theme.text_muted)
                .child(SharedString::from(months.to_string())),
        )
}

/// A genre choice in the Genre menu: one line, a check when picked.
fn genre_tile(theme: &Theme, name: &'static str, selected: bool) -> Div {
    choice_tile(theme, selected)
        .h(px(32.0))
        .px(px(10.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .text_size(ui_size(layout::TEXT_BODY))
        .child(div().min_w_0().truncate().child(name))
        .when(selected, |el| {
            el.child(icon(Icon::Check).size(px(13.0)).text_color(theme.accent))
        })
}

impl CollectionPage {
    /// The pill's clear button clears that filter (SRCH-02). Returns whether `key` was a
    /// collection menu.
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

    /// Keep the common offline filter next to the disclosure. The status tabs and text
    /// search stay in the header, and the same filter editors are used on all pages.
    pub(super) fn list_toolbar(
        &mut self,
        theme: &Theme,
        controls: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        let c = Collection::List;
        let query = self.collection_query(c, cx);
        let active = query
            .removable(&caps(c))
            .iter()
            .filter(|(field, _)| *field != QueryField::OnDisk)
            .count();
        let open = self.list_filters_open;
        let filters = list_button(theme, open || active > 0)
            .id("list-filters")
            .child(icon(Icon::Filter).size(px(15.0)))
            .child("Filters")
            .when(active > 0, |el| el.child(active.to_string()))
            .on_click(cx.listener(|this, _, _, cx| {
                this.select_open = None;
                this.list_filters_open = !this.list_filters_open;
                cx.notify();
            }));
        let disk = list_button(theme, query.on_disk)
            .id("f-disk")
            .child(icon(Icon::Folder).size(px(15.0)))
            .child("On disk")
            .tooltip(text_tooltip("Next on disk"))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.update_query(c, cx, |q| q.on_disk = !q.on_disk);
            }));
        let (shown, total) = self.collection_counts(c);
        let filtered = active > 0 || query.on_disk || !query.text.trim().is_empty();
        let left = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_SM))
            .child(filters)
            .child(disk)
            .when(filtered && total > 0, |el| {
                el.child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_muted)
                        .child(format!("{shown} of {total}")),
                )
            });
        let row = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .justify_between()
            .items_center()
            .gap(px(layout::SPACE_SM))
            .child(left)
            .child(controls);
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(layout::SPACE_MD))
            .px(px(PAGE_X))
            .pt(px(layout::SPACE_XS))
            .pb(px(layout::SPACE_LG))
            .child(row)
            .when(open, |el| el.child(self.filter_pills(c, theme, None, cx)))
    }

    /// The always-visible filter row for Search and Seasons.
    pub(crate) fn collection_toolbar(
        &mut self,
        c: Collection,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        // Seasons filters as you type in its own field, first in the pill row
        // (UX.md N4); Search's box is in its header.
        let field = (c != Collection::Search).then(|| self.page_filter_field(theme, 220.0, cx));
        let pills = self.filter_pills(c, theme, field, cx);
        let query = self.collection_query(c, cx);
        let (shown, total) = self.collection_counts(c);
        let text = query.text.trim().to_string();
        // Only filters the user set count: Seasons' own year and season pick the list, so
        // they would show "100 of 100 match" on an untouched page.
        let filtered = !text.is_empty()
            || !query.removable(&caps(c)).is_empty()
            || query.adult
            || (caps(c).supports(QueryField::List) && query.list.is_some());
        let count = (filtered && total > 0 && c != Collection::Search).then(|| {
            div()
                .flex_none()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .child(format!("{shown} of {total}"))
        });
        // The whole width is the filters': how the page is shown lives in its header.
        div()
            .flex_none()
            .px(px(PAGE_X))
            .pt(px(layout::SPACE_XS))
            .pb(px(layout::SPACE_MD))
            .child(pills.children(count))
    }

    /// Sort, group, columns and view. In the Anime List toolbar or the browse page header.
    pub(crate) fn collection_controls(
        &mut self,
        c: Collection,
        theme: &Theme,
        view: ViewMode,
        cx: &mut Context<Self>,
    ) -> Div {
        let columns_open = self.column_menu.is_some();
        let columns_button = (view == ViewMode::Table).then(|| {
            tool_button(theme, columns_open)
                .when(c == Collection::List, |el| el.bg(theme.bg.opacity(0.62)))
                .id("collection-columns")
                .child(icon(Icon::Settings).size(px(13.0)))
                .child("Columns")
                // The header right-click menu, opened at the button (LIST-02).
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                        this.column_target = None;
                        this.column_menu = Some(ev.position);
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
            .when(c == Collection::List, |el| {
                el.gap(px(layout::SPACE_SM)).flex_wrap().flex_shrink(1.0)
            })
            .child(self.sort_select(c, theme, cx))
            .child(self.group_select(c, theme, cx))
            .children(columns_button)
            .child(self.view_switch(c, theme, view, cx))
            .when(c != Collection::List, |el| {
                el.child(div().w(px(1.0)).h(px(18.0)).bg(hairline(0.08)))
            })
            .child(self.collection_more_menu(c, theme, cx))
    }

    /// `lead` (the filter field), one pill per supported filter, then Clear all.
    fn filter_pills(
        &mut self,
        c: Collection,
        theme: &Theme,
        lead: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Div {
        let caps = caps(c);
        let q = self.collection_query(c, cx);
        let mut bar = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .children(lead);
        if caps.supports(QueryField::List) {
            let mut options = vec![
                (ListScope::InList, "In list".to_string()),
                (ListScope::NotInList, "Not in list".to_string()),
            ];
            options.extend(
                ListGroup::ALL
                    .into_iter()
                    .map(|g| (ListScope::Status(g), g.name().to_string())),
            );
            let label = if matches!(q.list, Some(ListScope::InList | ListScope::NotInList)) {
                ""
            } else {
                "My list"
            };
            bar = bar.child(self.option_pill(
                c,
                theme,
                "f-list",
                label,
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
                    "Format",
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
                "Status",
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
            bar = bar.child(self.option_pill(
                c,
                theme,
                "f-score",
                "Avg score",
                MIN_SCORES.iter().map(|m| (*m, format!("{m}%+"))).collect(),
                q.min_score,
                |q, v| q.min_score = v,
                cx,
            ));
        }
        if c != Collection::List && caps.supports(QueryField::OnDisk) {
            bar = bar.child(self.toggle_pill(
                c,
                theme,
                "f-disk",
                "Next on disk",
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
                "Include adult",
                q.adult,
                |q| q.adult = !q.adult,
                cx,
            ));
        }
        let any = !q.removable(&caps).is_empty()
            || q.adult
            || (caps.supports(QueryField::List) && q.list.is_some());
        bar.when(any, |el| {
            let list_supported = caps.supports(QueryField::List);
            el.child(div().w(px(1.0)).h(px(18.0)).mx(px(4.0)).bg(theme.border))
                .child(
                    // Pill height and text size, so it sits in the row like the filters it
                    // clears instead of towering over them (#348).
                    btn_ghost(theme, "Clear all")
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .id("collection-clear-filters")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_query(c, cx, |q| {
                                q.clear_filters();
                                if list_supported {
                                    q.list = None;
                                }
                            });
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
                    select_row(theme, any_label(key), current.is_none())
                        .id(ElementId::from(SharedString::from(format!("{key}-any"))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_open = None;
                            this.update_query(c, cx, |q| set(q, None));
                        })),
                );
            for (i, (v, l)) in options.into_iter().enumerate() {
                let selected = current.as_ref() == Some(&v);
                // My list: "On / Not on my list", then the statuses as their own group.
                if key == "f-list" && i == 2 {
                    list = list.child(menu_separator());
                }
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
            let card = popover_card(theme).min_w(px(180.0)).child(list);
            el.child(float(
                ElementId::from(SharedString::from(format!("{key}-menu"))),
                card,
                layout::CONTROL_H + 4.0,
                CollectionPage::dismiss_select(cx),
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
        pill_frame(theme, on).child(
            div()
                .id(key)
                .h_full()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px(px(11.0))
                .cursor_pointer()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(if on { theme.text } else { theme.text_muted })
                .when(!on, |el| {
                    let text = theme.text;
                    el.rounded_full()
                        .hover(move |s| s.bg(ink(0.04)).text_color(text))
                })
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
            // Wide enough for "Any year" and its check mark on one line (#348).
            let mut years = menu_list("when-years").w(px(112.0)).max_h(px(236.0)).child(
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
                choice_tile(theme, season.is_none())
                    .w_full()
                    .p(px(10.0))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .child("Any season")
                    .id("when-season-any")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_open = None;
                        this.update_query(c, cx, |q| q.season = None);
                    })),
            );
            let card = popover_card(theme).child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(12.0))
                    .child(years)
                    .child(seasons),
            );
            el.child(float(
                "f-season-menu",
                card,
                layout::CONTROL_H + 4.0,
                CollectionPage::dismiss_select(cx),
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
        pill(theme, key, "Genres", first_and_more(&picked), open, cx).when(open, |el| {
            // Equal tiles in three columns, the same tiles as the Season menu: each genre is
            // a clear target, and picked ones fill with the accent like a set pill.
            let mut grid = div()
                .w(px(GENRE_COL_W * 3.0 + 12.0))
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(6.0));
            for (i, g) in GENRES.iter().enumerate() {
                let on = picked.iter().any(|p| p.eq_ignore_ascii_case(g));
                grid = grid.child(
                    genre_tile(theme, g, on)
                        .w(px(GENRE_COL_W))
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
            let text = theme.text;
            let clear = (!picked.is_empty()).then(|| {
                div().flex().flex_row().justify_end().child(
                    div()
                        .id("f-genre-clear")
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(layout::RADIUS_SM))
                        .cursor_pointer()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_muted)
                        .hover(move |s| s.bg(wash(0.06)).text_color(text))
                        .child("Clear")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_query(c, cx, |q| q.genres.clear());
                        })),
                )
            });
            let card = popover_card(theme)
                .p(px(10.0))
                .gap(px(8.0))
                .children(clear)
                .child(grid);
            el.child(float(
                "f-genre-menu",
                card,
                layout::CONTROL_H + 4.0,
                CollectionPage::dismiss_select(cx),
            ))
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
        let input = self.tag_input.clone();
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
                .child(seiton_ui::input::search_field(theme, &input))
                .when(!tags.is_empty(), |el| el.child(chips));
            el.child(float(
                "f-tag-menu",
                card,
                layout::CONTROL_H + 4.0,
                CollectionPage::dismiss_select(cx),
            ))
        })
    }

    /// Sort (LIST-03, SRCH-02): the key and its direction; the menu also flips direction.
    fn sort_select(&mut self, c: Collection, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let sort = self.sort_in_force(c);
        let has_text = !self.collection_query(c, cx).free_text().is_empty();
        let options = caps(c).sort_options(has_text);
        let key = "c-sort";
        let open = self.select_open == Some(key);
        let direction_icon = if sort.ascending {
            Icon::SortAsc
        } else {
            Icon::SortDesc
        };
        div()
            .relative()
            .child(
                tool_button(theme, open)
                    .when(c == Collection::List, |el| el.bg(theme.bg.opacity(0.62)))
                    .id("sort-trigger")
                    .child(div().text_color(theme.text_faint).child("Sort"))
                    .child(
                        div()
                            .text_color(theme.text)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(sort.key.label()),
                    )
                    .when(sort.key != seiton_core::query::SortKey::Relevance, |el| {
                        el.child(icon(direction_icon).size(px(14.0)))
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
                // "Sort by" with the direction beside it as two icons: a fill marks the
                // current one, with no border so the top of the menu stays one line.
                let mut head = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .pr(px(2.0))
                    .child(menu_heading(theme, "Sort by"));
                if sort.key != seiton_core::query::SortKey::Relevance {
                    let side = |asc: bool| {
                        let on = sort.ascending == asc;
                        let text = theme.text;
                        div()
                            .id(if asc { "sort-asc" } else { "sort-desc" })
                            .size(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(layout::CONTROL_RADIUS))
                            .cursor_pointer()
                            .text_color(if on { theme.text } else { theme.text_faint })
                            .when(on, |el| el.bg(wash(0.12)))
                            .when(!on, |el| {
                                el.hover(move |s| s.bg(wash(0.06)).text_color(text))
                            })
                            .child(
                                icon(if asc { Icon::SortAsc } else { Icon::SortDesc })
                                    .size(px(15.0)),
                            )
                            .tooltip(menu_tooltip(if asc { "Ascending" } else { "Descending" }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if sort.ascending != asc {
                                    this.update_query(c, cx, |q| q.sort = Sort::new(sort.key, asc));
                                }
                            }))
                    };
                    head = head.child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(2.0))
                            .child(side(true))
                            .child(side(false)),
                    );
                }
                let card =
                    popover_card(theme)
                        .w(px(220.0))
                        .child(head)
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
                        }));
                el.child(float(
                    "sort-menu",
                    card,
                    layout::CONTROL_H + 4.0,
                    CollectionPage::dismiss_select(cx),
                ))
            })
    }

    /// Group-by (SEAS-03), on every collection.
    fn group_select(&mut self, c: Collection, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let page = self.state.read(cx).page();
        // LIST-01: the All tab is always grouped, by list status unless another is picked.
        let all_tab = c == Collection::List && page == Page::AnimeList(ListTab::All);
        let current = effective_group_by(c, page, self.views.get(c).group_by);
        let key = "c-group";
        let open = self.select_open == Some(key);
        div()
            .relative()
            .child(
                tool_button(theme, open)
                    .when(c == Collection::List, |el| el.bg(theme.bg.opacity(0.62)))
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
                    .when(!all_tab, |el| {
                        el.child(
                            select_row(theme, "None", current.is_none())
                                .id("group-none")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_open = None;
                                    this.set_group_by(c, None, cx);
                                })),
                        )
                    });
                for g in GroupBy::ALL {
                    // A status tab of the list holds one status only.
                    if c == Collection::List && !all_tab && g == GroupBy::ListStatus {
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
                el.child(float(
                    "group-menu",
                    card,
                    layout::CONTROL_H + 4.0,
                    CollectionPage::dismiss_select(cx),
                ))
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
        let bar = SharedString::from(format!("view-{c:?}"));
        let mut track = segment_track(theme, bar.clone());
        if c == Collection::List {
            track = track.bg(theme.bg.opacity(0.62));
        }
        for (ix, &mode) in modes(c).iter().enumerate() {
            let (id, glyph, label) = match mode {
                ViewMode::Cards => ("view-cards", Icon::Grid, "Cards"),
                ViewMode::Table => ("view-table", Icon::List, "Table"),
                ViewMode::Details => ("view-details", Icon::Info, "Details"),
            };
            track = track.child(
                segment_icon(theme, bar.clone(), ix, glyph, mode == view)
                    .id(id)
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
                    .size(ui_size(layout::CONTROL_H))
                    .id("collection-more")
                    .tooltip(text_tooltip("More"))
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
                let menu_w = 240.0;
                let mut card = popover_card(theme).w(px(menu_w));
                if c == Collection::List {
                    card = card
                        .child(
                            item("more-export", "Export as Markdown\u{2026}")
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
                // Right-align the menu under the trailing trigger (#348).
                el.child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .w(px(menu_w))
                        .child(float(
                            "collection-more-menu",
                            card,
                            layout::CONTROL_H + 4.0,
                            CollectionPage::dismiss_select(cx),
                        )),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_rows_read_naturally() {
        assert_eq!(any_label("f-list"), "All anime");
        assert_eq!(any_label("f-status"), "Any");
        assert_eq!(any_label("f-format"), "Any");
    }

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
