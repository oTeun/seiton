//! Torrent filters (TOR-03/04, SET-TOR-03): the filter list of Settings > Torrents (10.6,
//! 11.3) and the filter editor: preset page, options and conditions, anime scope (10.1-10.5).
//! List changes save at once, like every other setting (#36).

use gpui::{
    AnyElement, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_core::{FuzzyDate, ListStatus};
use seiton_torrent::automatic::{action_word, filter_sentence};
use seiton_torrent::filter::{
    self, Condition, DiscardOption, Element, Filter, FilterAction, MatchMode, Operator, RankOrder,
};
use seiton_torrent::model::{Decision, MyStatus, SeriesStatus, SeriesType};
use seiton_ui::badge::{badge, notice_chip};
use seiton_ui::button::{btn_ghost, btn_primary, icon_button};
use seiton_ui::dialog::{dialog_card, dialog_title, modal};
use seiton_ui::icons::Icon;
use seiton_ui::input::{search_field, text_input};
use seiton_ui::theme::{Theme, hairline, layout, wash};
use seiton_ui::typography::ui_size;
use std::collections::HashSet;

use super::settings::{setting_row, settings_card};
use super::torrents::TorrentsPage;
use super::torrents::{TorConfirm, caption, checkbox, labeled, read_input, select_box, set_input};
use crate::date_picker::date_popover;

#[derive(Default)]
pub struct FilterUi {
    pub editor: Option<FilterEditor>,
}

/// Scope page groups (10.5): watching first, then the other list statuses.
const SCOPE_GROUPS: [(&str, &[ListStatus]); 5] = [
    (
        "Currently watching",
        &[ListStatus::Current, ListStatus::Repeating],
    ),
    ("Completed", &[ListStatus::Completed]),
    ("On hold", &[ListStatus::Paused]),
    ("Dropped", &[ListStatus::Dropped]),
    ("Plan to watch", &[ListStatus::Planning]),
];

pub struct FilterEditor {
    /// Index in the list; `None` = a new filter.
    index: Option<usize>,
    /// 0 presets, 1 options and conditions, 2 anime scope.
    page: u8,
    preset: usize,
    filter: Filter,
    name: Entity<InputState>,
    /// One value field per condition.
    values: Vec<Entity<InputState>>,
    anime_filter: Entity<InputState>,
    error: Option<String>,
    /// Expanded scope groups (only Currently watching at first, 10.5).
    scope_open: [bool; 5],
}

/// "Skip", "Select", "Prefer" or "Rank" as a pill (the list, the editor and Automatic
/// downloads, #165, #194).
pub(crate) fn action_pill(theme: &Theme, a: FilterAction) -> Div {
    let color = match a {
        FilterAction::Discard => None,
        FilterAction::Select => Some(theme.success),
        FilterAction::Prefer => Some(theme.accent),
        FilterAction::Rank => Some(theme.warning),
    };
    super::torrents::state_pill(theme, action_word(a), color)
}

/// "Matches 4 now": how many torrents of the current feed the filter's conditions match. A Rank
/// filter matches nearly everything, so it says how many episodes it picked the release of
/// (#194); an unsaved one has not ranked anything yet.
fn matches_text(
    f: &Filter,
    feed: &seiton_torrent::ExaminedFeed,
    lookup: Option<&seiton_torrent::SnapshotLookup>,
    user: &str,
) -> String {
    if f.action == FilterAction::Rank {
        if f.id == 0 {
            return "Ranks once saved".into();
        }
        let episodes: HashSet<_> = feed
            .items
            .iter()
            .filter(
                |i| matches!(&i.decision, Some(Decision::RankedLower { id, .. }) if *id == f.id),
            )
            .map(|i| {
                let ident = match i.media_id {
                    Some(m) if m.0 > 0 => Ok(m),
                    _ => Err(i.parsed.title.to_ascii_lowercase()),
                };
                (ident, i.episode_range())
            })
            .collect();
        return match episodes.len() {
            0 => "Decides no episodes now".into(),
            1 => "Decides 1 episode now".into(),
            n => format!("Decides {n} episodes now"),
        };
    }
    // The anime views are still being read (#254).
    let Some(lookup) = lookup else {
        return "Counting matches...".into();
    };
    let ctx = filter::EvalCtx { lookup, user };
    let n = feed
        .items
        .iter()
        .filter(|i| filter::filter_matches(f, i, &ctx))
        .count();
    match n {
        0 => "No matches now".into(),
        n => format!("Matches {n} now"),
    }
}

/// Fixed value choices for list-type elements (10.4): `(stored value, label)`.
fn value_choices(e: Element) -> Option<Vec<(String, String)>> {
    let v = |n: usize, l: &str| (n.to_string(), l.to_string());
    Some(match e {
        Element::FileCategory => ["Anime", "Batch", "Other"]
            .iter()
            .map(|s| (s.to_string(), s.to_string()))
            .collect(),
        Element::MetaStatus => SeriesStatus::ALL[1..]
            .iter()
            .map(|s| v(*s as usize, s.label()))
            .collect(),
        Element::MetaType => SeriesType::ALL[1..]
            .iter()
            .map(|s| v(*s as usize, s.label()))
            .collect(),
        Element::UserStatus => MyStatus::ALL
            .iter()
            .map(|s| v(*s as usize, s.label()))
            .collect(),
        Element::LocalEpisodeAvailable => vec![
            ("False".into(), "False".into()),
            ("True".into(), "True".into()),
        ],
        _ => return None,
    })
}

/// Suggestions for editable elements (10.4).
fn value_suggestions(e: Element) -> Vec<String> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect();
    match e {
        Element::FileSize => s(&["10 MiB", "100 MiB", "1 GiB"]),
        Element::EpisodeNumber | Element::MetaEpisodes => s(&["%watched%", "%total%"]),
        Element::EpisodeVersion => s(&["2", "3", "4", "0"]),
        Element::EpisodeVideoResolution => s(&["1080p", "720p", "480p", "400p"]),
        Element::EpisodeVideoType => s(&["h264", "x264", "XviD"]),
        Element::Seeders => s(&["5", "10", "1"]),
        Element::Source => s(&["nyaa", "animetosho", "subsplease", "tokyotosho"]),
        _ => Vec::new(),
    }
}

/// A condition value field that redraws the editor as it changes, so the sentence preview and
/// the match count follow the typing (8.11.4).
fn value_input(window: &mut Window, cx: &mut Context<TorrentsPage>, v: &str) -> Entity<InputState> {
    let e = new_input(window, cx, v);
    cx.subscribe(&e, |_, _, _: &InputEvent, cx| cx.notify())
        .detach();
    e
}

pub(crate) fn new_input<V: 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
    v: &str,
) -> Entity<InputState> {
    use gpui::AppContext as _;
    let e = cx.new(|cx| InputState::new(window, cx));
    let v = v.to_string();
    e.update(cx, |i, cx| i.set_value(v, window, cx));
    e
}

impl TorrentsPage {
    /// A date condition value: the text field plus a calendar that writes `YYYY-MM-DD`.
    fn filter_date_input(
        &self,
        theme: &Theme,
        i: usize,
        input: &Entity<InputState>,
        current: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = SharedString::from(format!("fe-date-{i}"));
        let value = FuzzyDate::parse(current);
        let open = self.dates.view(&key);
        let input = input.clone();
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(div().flex_1().min_w_0().child(text_input(theme, &input)))
            .child(
                div()
                    .relative()
                    .child(
                        icon_button(theme, Icon::Calendar, true)
                            .id(ElementId::from(key.clone()))
                            .on_click({
                                let key = key.clone();
                                cx.listener(move |this, _, _, cx| {
                                    this.dates.toggle(key.clone(), value);
                                    cx.notify();
                                })
                            }),
                    )
                    .when_some(open, |el, view| {
                        el.child(date_popover(
                            theme,
                            &key,
                            view,
                            value,
                            false,
                            30.0,
                            |this: &mut Self| &mut this.dates,
                            move |_, d, window, cx| set_input(&input, d.to_iso(), window, cx),
                            cx,
                        ))
                    }),
            )
            .into_any_element()
    }

    /// Stage a change of the filter list; OK commits it.
    /// Save the filter list at once, like every other setting (#36).
    pub(crate) fn tor_filters_save(&mut self, filters: Vec<Filter>, cx: &mut Context<Self>) {
        self.state.update(cx, |s, _| {
            s.services.torrents.set_filters(filters);
            s.torrent.filters = s.services.torrents.filters();
        });
        cx.notify();
    }

    /// The saved filter list.
    pub(crate) fn tor_filters_current(&self, cx: &gpui::App) -> Vec<Filter> {
        self.state.read(cx).torrent.filters.clone()
    }

    fn open_filter_editor(
        &mut self,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let filter = index
            .and_then(|i| self.tor_filters_current(cx).get(i).cloned())
            .unwrap_or_default();
        let name = new_input(window, cx, &filter.name);
        let values = filter
            .conditions
            .iter()
            .map(|c| value_input(window, cx, &c.value))
            .collect();
        let anime_filter = new_input(window, cx, "");
        self.ui.filters.editor = Some(FilterEditor {
            page: if index.is_some() { 1 } else { 0 },
            index,
            preset: 0,
            filter,
            name,
            values,
            anime_filter,
            error: None,
            scope_open: [true, false, false, false, false],
        });
        cx.notify();
    }

    /// Copy the edited fields back into the working filter.
    fn collect_editor(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.ui.filters.editor.as_mut() else {
            return;
        };
        ed.filter.name = read_input(&ed.name, cx);
        for (c, v) in ed.filter.conditions.iter_mut().zip(&ed.values) {
            let mut value = read_input(v, cx);
            // A purely numeric size gets " MiB" (10.4).
            if c.element == Element::FileSize
                && !value.is_empty()
                && value.chars().all(|ch| ch.is_ascii_digit() || ch == '.')
            {
                value.push_str(" MiB");
            }
            c.value = value;
        }
    }

    fn finish_filter_editor(&mut self, cx: &mut Context<Self>) {
        self.collect_editor(cx);
        let Some(ed) = self.ui.filters.editor.take() else {
            return;
        };
        if ed.filter.conditions.is_empty() && ed.filter.action != FilterAction::Rank {
            return;
        }
        let mut filters = self.tor_filters_current(cx);
        match ed.index {
            Some(i) if i < filters.len() => filters[i] = ed.filter,
            _ => filters.push(ed.filter),
        }
        self.tor_filters_save(filters, cx);
    }

    /// Settings > Torrents > Filters (11.3).
    pub(crate) fn torrent_filters_section(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let filters = self.tor_filters_current(cx);
        let settings = self.state.read(cx).torrent.settings.clone();
        let enabled = settings.filter.enabled;
        let n = filters.len();
        let (feed, lookup, user) = self.state.update(cx, |s, _| {
            (
                s.torrent.feed.clone(),
                s.torrent_lookup(),
                s.torrent_config().username,
            )
        });
        let names = lookup.clone().unwrap_or_default();
        let mut list = div().flex().flex_col();
        for (i, f) in filters.iter().enumerate() {
            let on = f.enabled;
            list = list.child(
                div()
                    .id(ElementId::from(SharedString::from(format!("tf-row-{i}"))))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(16.0))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(hairline(0.05))
                    .hover(|s| s.bg(wash(0.03)))
                    .when(!enabled, |el| el.opacity(0.5))
                    .child(
                        checkbox(theme, on)
                            .id(ElementId::from(SharedString::from(format!("tf-on-{i}"))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let mut fs = this.tor_filters_current(cx);
                                if let Some(f) = fs.get_mut(i) {
                                    f.enabled = !f.enabled;
                                }
                                this.tor_filters_save(fs, cx);
                            })),
                    )
                    .child(
                        div()
                            .w(px(64.0))
                            .flex_none()
                            .flex()
                            .child(action_pill(theme, f.action)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().child(SharedString::from(f.name.clone())))
                            .child(caption(theme, filter_sentence(f, names.as_ref())).truncate()),
                    )
                    .child(
                        caption(theme, matches_text(f, &feed, lookup.as_deref(), &user))
                            .flex_none(),
                    )
                    .child(
                        icon_button(theme, Icon::ChevronUp, i > 0)
                            .id(ElementId::from(SharedString::from(format!("tf-up-{i}"))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let mut fs = this.tor_filters_current(cx);
                                if i > 0 && i < fs.len() {
                                    fs.swap(i, i - 1);
                                    this.tor_filters_save(fs, cx);
                                }
                            })),
                    )
                    .child(
                        icon_button(theme, Icon::ChevronDown, i + 1 < n)
                            .id(ElementId::from(SharedString::from(format!("tf-down-{i}"))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let mut fs = this.tor_filters_current(cx);
                                if i + 1 < fs.len() {
                                    fs.swap(i, i + 1);
                                    this.tor_filters_save(fs, cx);
                                }
                            })),
                    )
                    .child(
                        btn_ghost(theme, "Edit")
                            .id(ElementId::from(SharedString::from(format!("tf-edit-{i}"))))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_filter_editor(Some(i), window, cx)
                            })),
                    )
                    .child(
                        icon_button(theme, Icon::Trash, true)
                            .id(ElementId::from(SharedString::from(format!("tf-del-{i}"))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let mut fs = this.tor_filters_current(cx);
                                if i < fs.len() {
                                    fs.remove(i);
                                    this.tor_filters_save(fs, cx);
                                }
                            })),
                    ),
            );
        }
        let toolbar =
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(4.0))
                .px(px(12.0))
                .py(px(8.0))
                .child(
                    btn_primary(theme, "Add new filter...")
                        .id("tf-add")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_filter_editor(None, window, cx)
                        })),
                )
                .child(
                    btn_ghost(theme, "Reset filters")
                        .id("tf-reset")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.ui.confirm = Some(TorConfirm::ResetFilters);
                            cx.notify();
                        })),
                );
        let toggle = |key: &'static str,
                      on: bool,
                      f: fn(&mut seiton_torrent::TorrentSettings, bool),
                      cx: &mut Context<Self>| {
            seiton_ui::toggle::toggle_switch(theme, key, on)
                .id(ElementId::from(SharedString::from(format!("{key}-sw"))))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state
                        .update(cx, |s, _| s.update_torrent_settings(|t| f(t, !on)));
                    cx.notify();
                }))
                .into_any_element()
        };
        settings_card(theme)
            .child(setting_row(
                theme,
                "Enable torrent filters",
                "Filters allow you to download the files you want and ignore the others.",
                toggle("tf-enabled", enabled, |t, v| t.filter.enabled = v, cx),
            ))
            .child(setting_row(
                theme,
                "Record decision traces",
                "Keep the \"Why?\" trace for every item (slower).",
                toggle(
                    "tf-trace",
                    settings.filter.debug_trace,
                    |t, v| t.filter.debug_trace = v,
                    cx,
                ),
            ))
            .child(list)
            .child(toolbar)
    }

    // ---- editor --------------------------------------------------------------------------

    pub(crate) fn render_filter_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let ed = self.ui.filters.editor.as_ref()?;
        let theme = Theme::of(cx).clone();
        let page = ed.page;
        // Editing starts at the options page; going back to the presets would replace it.
        let first_page = if ed.index.is_some() { 1 } else { 0 };
        let title = if ed.index.is_some() {
            "Edit Filter"
        } else {
            "Add New Filter"
        };
        let header = match page {
            0 => "Choose one of the preset filters, or create a custom one",
            1 => "Change filter options and add conditions",
            _ => {
                "Limit this filter to one or more anime title, or leave it blank to apply to all items"
            }
        };
        let body: AnyElement = match page {
            0 => self.filter_presets_page(&theme, cx).into_any_element(),
            1 => self.filter_options_page(&theme, cx).into_any_element(),
            _ => self.filter_scope_page(&theme, cx).into_any_element(),
        };
        let error = self
            .ui
            .filters
            .editor
            .as_ref()
            .and_then(|e| e.error.clone());
        let preview = (page > 0).then(|| self.filter_preview(&theme, cx));
        let footer = div()
            .flex()
            .flex_row()
            .gap(px(8.0))
            .child(
                btn_ghost(&theme, "Cancel")
                    .id("fe-cancel")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ui.filters.editor = None;
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
            .when(page > first_page, |el| {
                el.child(
                    btn_ghost(&theme, "Back")
                        .id("fe-back")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.collect_editor(cx);
                            if let Some(ed) = this.ui.filters.editor.as_mut() {
                                ed.page = ed.page.saturating_sub(1);
                                ed.error = None;
                            }
                            cx.notify();
                        })),
                )
            })
            .child(
                btn_primary(&theme, if page == 2 { "Finish" } else { "Next >" })
                    .id("fe-next")
                    .on_click(cx.listener(|this, _, window, cx| this.filter_next(window, cx))),
            );
        let card = dialog_card(&theme)
            .w(px(720.0))
            .id("fe-card")
            .child(dialog_title(&theme, title))
            .child(caption(&theme, header))
            .child(
                div()
                    .id("fe-scroll")
                    .max_h(px(460.0))
                    .overflow_y_scroll()
                    .child(body),
            )
            .children(preview)
            .children(error.map(|e| notice_chip(&theme, true, e)))
            .child(footer);
        Some(modal("fe-modal", window.viewport_size(), div().child(card)))
    }

    /// The edited filter in one sentence, and what it matches in the current feed (8.11.4).
    fn filter_preview(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let Some(ed) = self.ui.filters.editor.as_ref() else {
            return div();
        };
        let mut f = ed.filter.clone();
        for (c, v) in f.conditions.iter_mut().zip(&ed.values) {
            c.value = read_input(v, cx);
        }
        let (feed, lookup, user) = self.state.update(cx, |s, _| {
            (
                s.torrent.feed.clone(),
                s.torrent_lookup(),
                s.torrent_config().username,
            )
        });
        let sentence = if f.conditions.is_empty() && f.action != FilterAction::Rank {
            "Add a condition to say which torrents this filter is about.".to_string()
        } else {
            filter_sentence(&f, lookup.clone().unwrap_or_default().as_ref())
        };
        let matches = matches_text(&f, &feed, lookup.as_deref(), &user);
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .px(px(layout::SPACE_MD))
            .py(px(layout::SPACE_SM))
            .rounded(px(layout::CONTROL_RADIUS))
            .bg(wash(0.04))
            .child(action_pill(theme, f.action))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .child(SharedString::from(sentence)),
            )
            .child(caption(theme, matches).flex_none())
    }

    fn filter_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.collect_editor(cx);
        let Some(page) = self.ui.filters.editor.as_ref().map(|e| e.page) else {
            return;
        };
        match page {
            0 => {
                let preset = self.ui.filters.editor.as_ref().map(|e| e.preset);
                let choices: Vec<_> = filter::presets()
                    .into_iter()
                    .filter(|p| !p.is_default)
                    .collect();
                let f = preset
                    .and_then(|i| if i == 0 { None } else { choices.get(i - 1) })
                    .map(|p| p.filter.clone())
                    .unwrap_or_default();
                let name = new_input(window, cx, &f.name);
                let values = f
                    .conditions
                    .iter()
                    .map(|c| value_input(window, cx, &c.value))
                    .collect();
                if let Some(ed) = self.ui.filters.editor.as_mut() {
                    ed.filter = f;
                    ed.name = name;
                    ed.values = values;
                    ed.page = 1;
                }
            }
            1 => {
                if let Some(ed) = self.ui.filters.editor.as_mut() {
                    if ed.filter.conditions.is_empty() && ed.filter.action != FilterAction::Rank {
                        ed.error = Some(
                            "There must be at least one condition in order to create a filter. \
                             You may add a condition using the Add New Condition button, or by \
                             choosing a preset from the previous page."
                                .into(),
                        );
                    } else {
                        ed.error = None;
                        ed.page = 2;
                    }
                }
            }
            _ => self.finish_filter_editor(cx),
        }
        cx.notify();
    }

    fn filter_presets_page(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let current = self.ui.filters.editor.as_ref().map_or(0, |e| e.preset);
        let mut tiles = vec![(
            "(Custom)".to_string(),
            "Create a filter from scratch.".to_string(),
        )];
        tiles.extend(
            filter::presets()
                .into_iter()
                .filter(|p| !p.is_default)
                .map(|p| (p.filter.name, p.description)),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .children(tiles.into_iter().enumerate().map(|(i, (name, desc))| {
                div()
                    .id(ElementId::from(SharedString::from(format!(
                        "fe-preset-{i}"
                    ))))
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(layout::CONTROL_RADIUS))
                    .cursor_pointer()
                    .border_1()
                    .border_color(if i == current {
                        theme.accent_strong
                    } else {
                        hairline(0.06)
                    })
                    .hover(|s| s.bg(wash(0.04)))
                    .child(SharedString::from(name))
                    .child(caption(theme, desc))
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                        if let Some(ed) = this.ui.filters.editor.as_mut() {
                            ed.preset = i;
                        }
                        if ev.click_count() >= 2 {
                            this.filter_next(window, cx);
                        }
                        cx.notify();
                    }))
            }))
    }

    fn filter_options_page(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let open = self.ui.open.clone();
        let open = open.as_deref();
        let Some(ed) = self.ui.filters.editor.as_ref() else {
            return div();
        };
        let f = ed.filter.clone();
        let name = ed.name.clone();
        let values = ed.values.clone();
        let rank_row = (f.action == FilterAction::Rank).then(|| rank_by_row(theme, &f, open, cx));
        let list_anime = self.condition_anime(cx);
        let n = f.conditions.len();
        let mut conds = div().flex().flex_col().gap(px(6.0));
        for (i, c) in f.conditions.iter().enumerate() {
            let value = self.condition_value(theme, i, c, values.get(i), &list_anime, open, cx);
            conds = conds.child(condition_row(theme, i, n, c, value, open, cx));
        }

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(labeled(theme, "Name", text_input(theme, &name)))
            .child(filter_rule_row(theme, &f, open, cx))
            .children(rank_row)
            .children(action_help(f.action).map(|h| caption(theme, h)))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(if f.action == FilterAction::Rank {
                        "Conditions (optional)"
                    } else {
                        "Conditions"
                    }),
            )
            .child(conds)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .child(add_condition_button(theme, cx)),
            )
            .child(caption(
                theme,
                "Values may use variables like %watched% and %total%. Sizes: KB/MB/GB are \
                 decimal, KiB/MiB/GiB are binary.",
            ))
    }

    /// The anime a condition on the anime id can pick: the list except finished and dropped
    /// entries, after "(Unknown)".
    fn condition_anime(&self, cx: &gpui::App) -> Vec<(String, SharedString)> {
        let s = self.state.read(cx);
        let mut v: Vec<(String, SharedString)> = s
            .rows
            .iter()
            .filter(|r| {
                matches!(
                    r.entry.status,
                    ListStatus::Current
                        | ListStatus::Repeating
                        | ListStatus::Paused
                        | ListStatus::Planning
                )
            })
            .map(|r| (r.anime.id.0.to_string(), r.title.clone()))
            .collect();
        v.insert(0, ("0".into(), "(Unknown)".into()));
        v
    }

    /// The value of condition `i`: a select when its element has a fixed set of values, else
    /// a text or date field with suggestions.
    #[allow(clippy::too_many_arguments)]
    fn condition_value(
        &self,
        theme: &Theme,
        i: usize,
        c: &Condition,
        input: Option<&Entity<InputState>>,
        list_anime: &[(String, SharedString)],
        open: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(input) = input.cloned() else {
            return div().into_any_element();
        };
        let current_value = input.read(cx).value().to_string();
        if let Some(choices) = condition_choices(c.element, &current_value, list_anime) {
            return select_box(
                theme,
                open,
                format!("fe-val-{i}"),
                200.0,
                &current_value,
                choices,
                move |_, v: String, window, cx| set_input(&input, v, window, cx),
                cx,
            );
        }
        let suggestions = value_suggestions(c.element);
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                if matches!(c.element, Element::MetaDateStart | Element::MetaDateEnd) {
                    self.filter_date_input(theme, i, &input, &current_value, cx)
                } else {
                    text_input(theme, &input).into_any_element()
                },
            )
            .when(!suggestions.is_empty(), |el| {
                el.child(suggestion_badges(theme, i, suggestions, &input, cx))
            })
            .into_any_element()
    }

    fn filter_scope_page(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let Some(ed) = self.ui.filters.editor.as_ref() else {
            return div();
        };
        let ids = ed.filter.anime_ids.clone();
        let search = ed.anime_filter.clone();
        let scope_open = ed.scope_open;
        let q = read_input(&search, cx).to_lowercase();
        let s = self.state.read(cx);
        let titles: Vec<String> = ids
            .iter()
            .map(|id| {
                s.row(*id)
                    .map_or_else(|| format!("#{}", id.0), |r| r.title.to_string())
            })
            .collect();
        let mut rows: Vec<_> = s
            .rows
            .iter()
            .filter(|r| q.is_empty() || r.title.to_lowercase().contains(&q))
            .map(|r| (r.anime.id, r.title.clone(), r.entry.status, r.anime.status))
            .collect();
        rows.sort_by_key(|(_, t, _, _)| t.to_lowercase());
        let mut list = div().flex().flex_col();
        for (gi, (label, statuses)) in SCOPE_GROUPS.iter().enumerate() {
            let group: Vec<_> = rows
                .iter()
                .filter(|(_, _, st, _)| statuses.contains(st))
                .collect();
            if group.is_empty() {
                continue;
            }
            // A search shows every group expanded.
            let open = scope_open[gi] || !q.is_empty();
            let checked = group.iter().filter(|(id, ..)| ids.contains(id)).count();
            list = list.child(
                div()
                    .id(ElementId::from(SharedString::from(format!("fe-sg-{gi}"))))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .py(px(5.0))
                    .cursor_pointer()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(
                        seiton_ui::icons::icon(if open {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        })
                        .size(px(12.0))
                        .text_color(theme.text_faint),
                    )
                    .child(SharedString::from(if checked > 0 {
                        format!("{label} ({}, {checked} selected)", group.len())
                    } else {
                        format!("{label} ({})", group.len())
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(ed) = this.ui.filters.editor.as_mut() {
                            ed.scope_open[gi] = !ed.scope_open[gi];
                        }
                        cx.notify();
                    })),
            );
            if !open {
                continue;
            }
            for (id, title, _, airing) in group.into_iter().take(300) {
                let id = *id;
                let on = ids.contains(&id);
                let dot = match airing {
                    Some(seiton_core::AiringStatus::Releasing) => theme.success,
                    Some(seiton_core::AiringStatus::Finished) => theme.accent,
                    Some(seiton_core::AiringStatus::NotYetReleased) => theme.warning,
                    _ => seiton_ui::theme::ink(0.2),
                };
                list = list.child(
                    div()
                        .id(ElementId::from(SharedString::from(format!(
                            "fe-sc-{}",
                            id.0
                        ))))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .py(px(4.0))
                        .pl(px(18.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(wash(0.03)))
                        .child(checkbox(theme, on))
                        .child(div().size(px(7.0)).flex_none().rounded_full().bg(dot))
                        .child(div().flex_1().truncate().child(title.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(ed) = this.ui.filters.editor.as_mut() {
                                if let Some(p) = ed.filter.anime_ids.iter().position(|x| *x == id) {
                                    ed.filter.anime_ids.remove(p);
                                } else {
                                    ed.filter.anime_ids.push(id);
                                }
                            }
                            cx.notify();
                        })),
                );
            }
        }
        let limited = if titles.is_empty() {
            "Currently limited to: (nothing)".to_string()
        } else {
            format!("Currently limited to: {}", titles.join(", "))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(search_field(theme, &search))
            .child(list)
            .child(caption(theme, limited))
    }
}

/// Match, Action and Skipped items: how the filter combines its conditions and what it does.
fn filter_rule_row(
    theme: &Theme,
    f: &Filter,
    open: Option<&str>,
    cx: &mut Context<TorrentsPage>,
) -> Div {
    let match_sel = select_box(
        theme,
        open,
        "fe-match",
        170.0,
        &f.match_mode,
        MatchMode::ALL
            .iter()
            .map(|m| (*m, SharedString::from(m.label())))
            .collect(),
        |this: &mut TorrentsPage, v, _, _| {
            if let Some(ed) = this.ui.filters.editor.as_mut() {
                ed.filter.match_mode = v;
            }
        },
        cx,
    );
    let action_sel = select_box(
        theme,
        open,
        "fe-action",
        280.0,
        &f.action,
        FilterAction::ALL
            .iter()
            .map(|m| (*m, SharedString::from(m.label())))
            .collect(),
        |this: &mut TorrentsPage, v, _, _| {
            if let Some(ed) = this.ui.filters.editor.as_mut() {
                ed.filter.action = v;
                if matches!(v, FilterAction::Select | FilterAction::Rank) {
                    ed.filter.option = DiscardOption::Default;
                }
            }
        },
        cx,
    );
    let option_sel = (!matches!(f.action, FilterAction::Select | FilterAction::Rank)).then(|| {
        select_box(
            theme,
            open,
            "fe-option",
            220.0,
            &f.option,
            DiscardOption::ALL
                .iter()
                .map(|m| (*m, SharedString::from(m.label())))
                .collect(),
            |this: &mut TorrentsPage, v, _, _| {
                if let Some(ed) = this.ui.filters.editor.as_mut() {
                    ed.filter.option = v;
                }
            },
            cx,
        )
    });
    div()
        .flex()
        .flex_row()
        .gap(px(12.0))
        .child(labeled(theme, "Match", match_sel))
        .child(labeled(theme, "Action", action_sel))
        .children(option_sel.map(|s| labeled(theme, "Skipped items", s)))
}

/// What Prefer and Rank filters do.
fn action_help(action: FilterAction) -> Option<&'static str> {
    match action {
        FilterAction::Prefer => Some(
            "Scoped to specific anime this skips non-matching releases; unscoped it only \
             removes lower-preference duplicates of the same episode.",
        ),
        FilterAction::Rank => Some(
            "Rank filters never select or skip. Of the selected releases of one episode, the \
             best value wins; releases without a value, or that the conditions leave out, come \
             last. Rank filters count after Prefer filters, in list order.",
        ),
        _ => None,
    }
}

/// Rank by (#194): which number, and which way.
fn rank_by_row(
    theme: &Theme,
    f: &Filter,
    open: Option<&str>,
    cx: &mut Context<TorrentsPage>,
) -> Div {
    let element_sel = select_box(
        theme,
        open,
        "fe-rank-el",
        240.0,
        &f.rank.element,
        Element::RANKABLE
            .iter()
            .map(|e| (*e, SharedString::from(e.label())))
            .collect(),
        |this: &mut TorrentsPage, v, _, _| {
            if let Some(ed) = this.ui.filters.editor.as_mut() {
                ed.filter.rank.element = v;
            }
        },
        cx,
    );
    let order_sel = select_box(
        theme,
        open,
        "fe-rank-order",
        160.0,
        &f.rank.order,
        RankOrder::ALL
            .iter()
            .map(|o| (*o, SharedString::from(o.label())))
            .collect(),
        |this: &mut TorrentsPage, v, _, _| {
            if let Some(ed) = this.ui.filters.editor.as_mut() {
                ed.filter.rank.order = v;
            }
        },
        cx,
    );
    let how = match f.rank.order {
        RankOrder::Higher => "Higher first: the release with the highest value wins.",
        RankOrder::Lower => "Lower first: the release with the lowest value wins.",
    };
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(labeled(
            theme,
            "Rank by",
            div()
                .flex()
                .flex_row()
                .gap(px(12.0))
                .child(element_sel)
                .child(order_sel),
        ))
        .child(caption(theme, how))
}

/// The values condition `element` can be picked from; `None` when it is typed.
fn condition_choices(
    element: Element,
    current_value: &str,
    list_anime: &[(String, SharedString)],
) -> Option<Vec<(String, SharedString)>> {
    if element == Element::MetaId {
        let mut v = list_anime.to_vec();
        if !current_value.is_empty() && !v.iter().any(|(id, _)| id == current_value) {
            // D-27: keep a stored id that is not in the pick list.
            v.push((
                current_value.to_string(),
                format!("{current_value} (?)").into(),
            ));
        }
        Some(v)
    } else {
        value_choices(element).map(|v| v.into_iter().map(|(a, b)| (a, b.into())).collect())
    }
}

/// Clickable example values below a condition's text field.
fn suggestion_badges(
    theme: &Theme,
    i: usize,
    suggestions: Vec<String>,
    input: &Entity<InputState>,
    cx: &mut Context<TorrentsPage>,
) -> Div {
    div().flex().flex_row().flex_wrap().gap(px(4.0)).children(
        suggestions.into_iter().enumerate().map(|(j, s)| {
            let input = input.clone();
            let label = s.clone();
            badge(theme, label)
                .id(ElementId::from(SharedString::from(format!(
                    "fe-sug-{i}-{j}"
                ))))
                .cursor_pointer()
                .on_click(
                    cx.listener(move |_, _, window, cx| set_input(&input, s.clone(), window, cx)),
                )
        }),
    )
}

/// One condition of `n`: element, operator and value, then move up, move down and remove.
fn condition_row(
    theme: &Theme,
    i: usize,
    n: usize,
    c: &Condition,
    value: AnyElement,
    open: Option<&str>,
    cx: &mut Context<TorrentsPage>,
) -> Div {
    div()
        .flex()
        .flex_row()
        .items_start()
        .gap(px(6.0))
        .child(element_select(theme, i, c, open, cx))
        .child(operator_select(theme, i, c, open, cx))
        .child(div().flex_1().min_w_0().child(value))
        .children(condition_buttons(theme, i, n, cx))
}

/// What condition `i` looks at. Another element starts with its first operator and value.
fn element_select(
    theme: &Theme,
    i: usize,
    c: &Condition,
    open: Option<&str>,
    cx: &mut Context<TorrentsPage>,
) -> AnyElement {
    select_box(
        theme,
        open,
        format!("fe-el-{i}"),
        200.0,
        &c.element,
        Element::ALL
            .iter()
            .map(|e| (*e, SharedString::from(e.label())))
            .collect(),
        move |this: &mut TorrentsPage, v: Element, window, cx| {
            let first = v.operators()[0];
            let value = value_choices(v)
                .and_then(|c| c.first().map(|(v, _)| v.clone()))
                .unwrap_or_default();
            if let Some(ed) = this.ui.filters.editor.as_mut()
                && let Some(c) = ed.filter.conditions.get_mut(i)
            {
                c.element = v;
                c.op = first;
                c.value = value.clone();
                if let Some(input) = ed.values.get(i).cloned() {
                    set_input(&input, value, window, cx);
                }
            }
        },
        cx,
    )
}

/// How condition `i` compares.
fn operator_select(
    theme: &Theme,
    i: usize,
    c: &Condition,
    open: Option<&str>,
    cx: &mut Context<TorrentsPage>,
) -> AnyElement {
    select_box(
        theme,
        open,
        format!("fe-op-{i}"),
        170.0,
        &c.op,
        c.element
            .operators()
            .iter()
            .map(|o: &Operator| (*o, SharedString::from(o.label())))
            .collect(),
        move |this: &mut TorrentsPage, v, _, _| {
            if let Some(ed) = this.ui.filters.editor.as_mut()
                && let Some(c) = ed.filter.conditions.get_mut(i)
            {
                c.op = v;
            }
        },
        cx,
    )
}

/// Move condition `i` of `n` up or down, or remove it.
fn condition_buttons(
    theme: &Theme,
    i: usize,
    n: usize,
    cx: &mut Context<TorrentsPage>,
) -> [gpui::Stateful<Div>; 3] {
    let up = icon_button(theme, Icon::ChevronUp, i > 0)
        .id(ElementId::from(SharedString::from(format!("fe-cup-{i}"))))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.collect_editor(cx);
            if let Some(ed) = this.ui.filters.editor.as_mut()
                && i > 0
            {
                ed.filter.conditions.swap(i, i - 1);
                ed.values.swap(i, i - 1);
            }
            cx.notify();
        }));
    let down = icon_button(theme, Icon::ChevronDown, i + 1 < n)
        .id(ElementId::from(SharedString::from(format!("fe-cdn-{i}"))))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.collect_editor(cx);
            if let Some(ed) = this.ui.filters.editor.as_mut()
                && i + 1 < ed.filter.conditions.len()
            {
                ed.filter.conditions.swap(i, i + 1);
                ed.values.swap(i, i + 1);
            }
            cx.notify();
        }));
    let remove = icon_button(theme, Icon::Trash, true)
        .id(ElementId::from(SharedString::from(format!("fe-cdel-{i}"))))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.collect_editor(cx);
            if let Some(ed) = this.ui.filters.editor.as_mut()
                && i < ed.filter.conditions.len()
            {
                ed.filter.conditions.remove(i);
                ed.values.remove(i);
            }
            cx.notify();
        }));
    [up, down, remove]
}

/// Adds an empty condition of the first kind.
fn add_condition_button(theme: &Theme, cx: &mut Context<TorrentsPage>) -> gpui::Stateful<Div> {
    btn_ghost(theme, "Add new condition...")
        .id("fe-add-cond")
        .on_click(cx.listener(|this, _, window, cx| {
            this.collect_editor(cx);
            let input = value_input(window, cx, "");
            if let Some(ed) = this.ui.filters.editor.as_mut() {
                ed.filter.conditions.push(Condition::new(
                    Element::ALL[0],
                    Element::ALL[0].operators()[0],
                    "",
                ));
                ed.values.push(input);
            }
            cx.notify();
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_values_cover_list_elements() {
        assert_eq!(value_choices(Element::MetaStatus).unwrap().len(), 3);
        assert_eq!(value_choices(Element::UserStatus).unwrap()[5].0, "5");
        assert!(value_choices(Element::FileTitle).is_none());
        assert_eq!(value_suggestions(Element::FileSize).len(), 3);
    }
}
