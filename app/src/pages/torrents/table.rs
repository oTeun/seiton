//! What the Torrents page shows (#438): the downloads in groups, as a table.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Div, ElementId, InteractiveElement as _, IntoElement as _, Modifiers,
    MouseButton, MouseDownEvent, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use seiton_core::AnimeId;
use seiton_torrent::util::format_size;
use seiton_torrent::{ClientKind, ParsedRelease, TransferAction};
use seiton_ui::anime::{CHECK_W, ROW_THUMB_W, checkbox};
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::cut_text::cut_text;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::eased::eased_fill;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::search_field;
use seiton_ui::menu::{float, menu_row, popover_card};
use seiton_ui::notice::{Severity, notice};
use seiton_ui::page::page_header;
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, hairline, ink, layout, wash};
use seiton_ui::typography::{tabular, ui_size};

use super::rows::{Action, Column, Group, Row, compare, rows};
use super::{PageEvent, TorrentsPage, read_input};
use crate::nav::Page;
use crate::pages::collection::PAGE_X;
use crate::pages::collection::filters::tool_button;
use crate::pages::empty_state;
use crate::pages::releases::{episode_label, web_link};
use crate::posters::poster_for;
use crate::shell::Shell;
use crate::state::AppState;

const GAP: f32 = 20.0;
const ROW_H: f32 = 60.0;
/// The checkbox stands on the page's left edge.
const ROW_PL: f32 = PAGE_X - (CHECK_W - 15.0) / 2.0;
const ACTION_W: f32 = 28.0;
const ACTION_GAP: f32 = layout::SPACE_XS;
const ACTIONS_W: f32 = ACTION_W * 2.0 + ACTION_GAP;
const FILTER_W: f32 = 220.0;
const BAR_W: f32 = 104.0;
/// Below this width of the page, Size and Seeds go.
const WIDE: f32 = 900.0;
const MORE: &str = "tor-more";

/// The columns after the title.
const COLUMNS: [(Column, &str, f32); 5] = [
    (Column::Progress, "Progress", BAR_W + 50.0),
    (Column::Speed, "Speed", 92.0),
    (Column::Left, "Left", 70.0),
    (Column::Size, "Size", 60.0),
    (Column::Seeds, "Seeds", 44.0),
];

/// A row with its words.
pub(super) struct View {
    pub row: Row,
    pub title: SharedString,
    episode: SharedString,
    subline: SharedString,
}

impl View {
    /// "Frieren Ep 5", or just the title when the row has no episode.
    pub fn name(&self) -> String {
        if self.episode.is_empty() {
            self.title.to_string()
        } else {
            format!("{} {}", self.title, self.episode)
        }
    }
}

/// What the views were made from.
pub(super) type ViewsKey = (u64, u64, u64, u64, i64);

/// "3 min", "2 h 10 min", "4 d".
fn time_left(secs: i64) -> String {
    let minutes = (secs + 59) / 60;
    match minutes {
        ..60 => format!("{minutes} min"),
        60..1440 if minutes % 60 == 0 => format!("{} h", minutes / 60),
        60..1440 => format!("{} h {} min", minutes / 60, minutes % 60),
        _ => format!("{} d", minutes / 1440),
    }
}

/// A speed with its arrow; nothing at a standstill.
fn speed(theme: &Theme, arrow: &'static str, bytes: u64) -> Option<Div> {
    (bytes > 0).then(|| {
        div()
            .flex()
            .flex_row()
            .gap(px(4.0))
            .child(div().text_color(theme.text_faint).child(arrow))
            .child(format!("{}/s", format_size(bytes)))
    })
}

fn row_id(what: &str, id: i64) -> ElementId {
    SharedString::from(format!("tor-{what}-{id}")).into()
}

/// "Built-in · Port 6881 is in use".
fn client_problem(client: ClientKind, reason: &str) -> String {
    let reason = reason.trim_end_matches('.');
    format!("{} \u{b7} {reason}", client.label())
}

impl TorrentsPage {
    /// Every row, as the page and its menus use them.
    pub(super) fn views(&mut self, cx: &gpui::App) -> Rc<Vec<View>> {
        let state = self.state.read(cx);
        let now = AppState::now();
        let key = (
            state.torrent.version,
            state.titles_version,
            state.list_version(),
            state.data_version,
            now / 10,
        );
        if let Some((at, views)) = &self.ui.views
            && *at == key
        {
            return views.clone();
        }
        let views: Vec<View> = rows(&state.torrent.downloads, |c| state.transfers_of(c), now)
            .into_iter()
            .map(|row| {
                let release = ParsedRelease::parse(&row.release);
                let anime = row.media_id.and_then(|id| state.anime(id));
                let (title, episode) = match (row.media_id, anime) {
                    (Some(id), Some(_)) => (state.display_title(id), row.episodes),
                    _ => (row.release.clone(), None),
                };
                let episode = episode
                    .map(|(a, b)| episode_label(anime, a, (b > a).then_some(b)).to_string())
                    .unwrap_or_default();
                let subline = row_subline(
                    row.group,
                    row.error.as_deref(),
                    &episode,
                    &release.release_group,
                    &release.video_resolution,
                );
                View {
                    row,
                    title: title.into(),
                    episode: episode.into(),
                    subline: subline.into(),
                }
            })
            .collect();
        let views = Rc::new(views);
        self.ui.views = Some((key, views.clone()));
        let known = |id: &i64| views.iter().any(|v| v.row.id == *id);
        self.ui.selected.retain(known);
        views
    }

    /// The rows that match the search field, in groups, each in the chosen order.
    fn grouped<'a>(&self, views: &'a [View], cx: &gpui::App) -> Vec<(Group, Vec<&'a View>)> {
        let filter = read_input(&self.ui.filter, cx).to_lowercase();
        let hit = |v: &View| {
            filter.is_empty()
                || v.title.to_lowercase().contains(&filter)
                || v.row.release.to_lowercase().contains(&filter)
        };
        let (by, ascending) = self.ui.sort;
        let groups = Group::ALL.map(|g| {
            let of_group = |v: &&View| v.row.group == g && hit(v);
            let mut of: Vec<&View> = views.iter().filter(of_group).collect();
            of.sort_by(|a, b| compare((&a.row, &a.title), (&b.row, &b.title), by, ascending));
            (g, of)
        });
        groups.into_iter().filter(|(_, v)| !v.is_empty()).collect()
    }

    /// Do `action` with the rows `ids` that take it.
    pub(super) fn act(&mut self, ids: &[i64], action: Action, cx: &mut Context<Self>) {
        let views = self.views(cx);
        let rows = views.iter().map(|v| &v.row);
        let rows: Vec<&Row> = rows
            .filter(|r| ids.contains(&r.id) && r.takes(action))
            .collect();
        let svc = self.tor_svc(cx);
        let transfer_action = match action {
            Action::Pause | Action::Stop => TransferAction::Pause,
            Action::Resume | Action::Retry | Action::Start => TransferAction::Resume,
            Action::Remove => TransferAction::Remove,
            Action::RemoveWithFiles => TransferAction::RemoveWithFiles,
        };
        let removes = matches!(action, Action::Remove | Action::RemoveWithFiles);
        for client in ClientKind::ALL {
            let of: Vec<&&Row> = rows.iter().filter(|r| r.client == *client).collect();
            let hashes: Vec<String> = of
                .iter()
                .filter_map(|r| Some(r.transfer.as_ref()?.hash.clone()))
                .collect();
            if hashes.is_empty() {
                continue;
            }
            // Their downloads go once the client let go of them.
            let done = of.iter().filter(|r| removes && r.transfer.is_some());
            let forget = done.flat_map(|r| r.ids.clone()).collect();
            self.state.update(cx, |s, cx| {
                s.act_on_transfers(*client, hashes, transfer_action, forget, cx)
            });
        }
        for id in rows.iter().filter(|r| r.transfer.is_none()).map(|r| r.id) {
            match action {
                Action::Retry => svc.retry_download(id),
                Action::Start | Action::Resume => svc.start_download(id),
                Action::Pause => svc.hold_download(id),
                Action::Remove => svc.remove_download(id),
                Action::Stop | Action::RemoveWithFiles => {}
            }
        }
        if removes {
            self.ui.selected.clear();
        }
        cx.notify();
    }

    /// Ask first when files go too.
    pub(super) fn choose(&mut self, ids: Vec<i64>, action: Action, cx: &mut Context<Self>) {
        if action == Action::RemoveWithFiles {
            self.ui.confirm = Some(ids);
            cx.notify();
        } else {
            self.act(&ids, action, cx);
        }
    }

    pub(super) fn open_folders(&mut self, ids: &[i64], cx: &mut Context<Self>) {
        let views = self.views(cx);
        let of = views.iter().filter(|v| ids.contains(&v.row.id));
        let mut folders: Vec<_> = of.filter_map(|v| v.row.folder()).collect();
        folders.sort();
        folders.dedup();
        folders.retain(|f| f.is_dir());
        let error = if folders.is_empty() {
            Some("No folder yet".to_string())
        } else {
            let opened = folders.iter().map(|f| seiton_platform::shell::open_path(f));
            opened
                .filter_map(Result::err)
                .next()
                .map(|e| format!("Could not open folder: {e}"))
        };
        if let Some(e) = error {
            self.state.update(cx, |s, cx| {
                s.flash(e, false);
                cx.notify();
            });
        }
    }

    pub(super) fn page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let theme = Theme::of(cx).clone();
        self.state.update(cx, |s, cx| s.poll_transfers(cx));
        let views = self.views(cx);
        self.want_anime(&views, cx);
        let groups = self.grouped(&views, cx);
        let wide = {
            let sidebar = Shell::sidebar_width_at_rest(self.state.read(cx), window);
            f32::from(window.viewport_size().width) - sidebar >= WIDE
        };
        let page = div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .child(self.header(&theme, &views, cx))
            .children(self.rules_notice_card(&theme, cx))
            .children(self.client_notice(&theme, cx))
            .children(self.builtin_notice(&theme, cx));
        if views.is_empty() {
            // A client that was not asked yet can still have some.
            let waits = self.state.read(cx).waits_for_transfers();
            let empty = (!waits).then(|| empty_state(&theme, Icon::Magnet, "No torrents", ""));
            return page.child(div().flex_1().flex().children(empty));
        }
        let shown: Rc<Vec<i64>> = Rc::new(
            groups
                .iter()
                .flat_map(|(_, v)| v)
                .map(|v| v.row.id)
                .collect(),
        );
        let mut list = div().flex().flex_col().pb(px(72.0));
        for (group, views) in &groups {
            list = list.child(self.group_heading(&theme, *group, views, cx));
            for v in views {
                list = list.child(self.row(&theme, v, &shown, wide, cx));
            }
        }
        let body = if groups.is_empty() {
            empty_state(&theme, Icon::Search, "No matches", "").into_any_element()
        } else {
            seiton_ui::scroll::scroll_column("page-scroll", &self.scroll, list).into_any_element()
        };
        page.child(self.toolbar(&theme, &views, cx))
            .child(self.table_head(&theme, &shown, wide, cx))
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
            .children(self.selection_bar(&theme, &views, cx))
    }

    /// Titles and covers of anime that are not on the list.
    fn want_anime(&self, views: &[View], cx: &mut Context<Self>) {
        let ids = views.iter().filter_map(|v| v.row.media_id);
        let missing = self.state.read(cx).unknown_anime(ids);
        if !missing.is_empty() {
            let page = cx.entity();
            cx.defer(move |cx| {
                page.update(cx, |_, cx| cx.emit(PageEvent::WantAnime(missing)));
            });
        }
    }

    /// What `r` shows is what an unreachable client said last.
    fn is_stale(&self, r: &Row, cx: &App) -> bool {
        let t = &self.state.read(cx).torrent;
        t.out_of_reach.is_some() && r.client == t.settings.download.client && r.transfer.is_some()
    }

    fn header(&self, theme: &Theme, views: &[View], cx: &App) -> impl gpui::IntoElement {
        let live: Vec<&Row> = views
            .iter()
            .map(|v| &v.row)
            .filter(|r| !self.is_stale(r, cx))
            .collect();
        let total = |of: fn(&Row) -> u64| live.iter().map(|r| of(r)).sum::<u64>();
        let speeds = [
            speed(theme, "\u{2193}", total(Row::down)),
            speed(theme, "\u{2191}", total(Row::up)),
        ];
        page_header(Page::Torrents.title()).action(
            div()
                .flex()
                .flex_row()
                .gap(px(layout::SPACE_LG))
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .font_features(tabular())
                .children(speeds.into_iter().flatten()),
        )
    }

    /// The selected client does not answer.
    fn client_notice(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let t = &self.state.read(cx).torrent;
        let client = t.settings.download.client;
        let wait = t.client_wait.clone().filter(|w| w.client == client);
        if wait.is_none() && t.out_of_reach.is_none() {
            return None;
        }
        let starting = wait.as_ref().is_some_and(|w| w.starting);
        let name = client.label();
        let bar = if starting {
            let text = format!("Starting {name}\u{2026}");
            notice(theme, Severity::Info, text, None)
        } else {
            let text = match &t.out_of_reach {
                Some(e) if !e.is_unreachable() => client_problem(client, &e.to_string()),
                _ => format!("{name} unreachable"),
            };
            notice(theme, Severity::Error, text, None)
        };
        // One that refuses the password runs already.
        let closed = t.out_of_reach.as_ref().is_none_or(|e| e.is_unreachable());
        let start = (closed && !starting && wait.is_none_or(|w| w.can_start)).then(|| {
            btn_ghost(theme, "Start")
                .id("tor-start-client")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |s, cx| {
                        s.start_torrent_client(client);
                        cx.notify();
                    });
                }))
        });
        let bar = bar
            .children(start)
            .child(self.settings_button(theme, "tor-notice-settings", cx));
        Some(div().px(px(PAGE_X)).pb(px(layout::SPACE_LG)).child(bar))
    }

    /// The built-in client does not run, but should: also after a switch to another one. Seiton
    /// tries again by itself.
    fn builtin_notice(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let reason = self.state.read(cx).torrent.builtin_error.as_ref()?;
        let text = client_problem(ClientKind::Builtin, reason);
        let bar = notice(theme, Severity::Error, text, None).child(self.settings_button(
            theme,
            "tor-builtin-settings",
            cx,
        ));
        Some(div().px(px(PAGE_X)).pb(px(layout::SPACE_LG)).child(bar))
    }

    fn settings_button(
        &self,
        theme: &Theme,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        icon_button(theme, Icon::Settings, true)
            .id(id)
            .size(ui_size(layout::CONTROL_H))
            .tooltip(text_tooltip("Torrent settings"))
            .on_click(cx.listener(|_, _, _, cx| {
                cx.emit(PageEvent::OpenTorrentSettings);
            }))
    }

    /// The search field, and Settings and More at the right.
    fn toolbar(&mut self, theme: &Theme, views: &[View], cx: &mut Context<Self>) -> Div {
        let all = [
            (Action::Pause, Icon::Pause, "Pause all"),
            (Action::Resume, Icon::Download, "Resume all"),
            (Action::Stop, Icon::Stop, "Stop all seeding"),
        ];
        let items: Vec<_> = all
            .into_iter()
            .filter_map(|(action, glyph, label)| {
                let takes = |r: &Row| {
                    r.takes(action) || (action == Action::Resume && r.takes(Action::Start))
                };
                let of = views.iter().filter(|v| takes(&v.row));
                let ids: Vec<i64> = of.map(|v| v.row.id).collect();
                (!ids.is_empty()).then_some((action, glyph, label, ids))
            })
            .collect();
        let open = self.ui.open.as_deref() == Some(MORE);
        let enabled = !items.is_empty();
        let more = icon_button(theme, Icon::More, enabled)
            .id(MORE)
            .size(ui_size(layout::CONTROL_H))
            .when(enabled, |el| {
                el.tooltip(text_tooltip("More"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let open = this.ui.open.as_deref() == Some(MORE);
                        this.ui.open = (!open).then(|| MORE.into());
                        cx.notify();
                    }))
            });
        let menu = (open && enabled).then(|| {
            let rows = items.into_iter().map(|(action, glyph, label, ids)| {
                menu_row(theme, false)
                    .id(label)
                    .child(icon(glyph).size(px(14.0)).text_color(theme.text_muted))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ui.open = None;
                        this.act(&ids, action, cx);
                        if action == Action::Resume {
                            this.act(&ids, Action::Start, cx);
                        }
                    }))
            });
            let menu_w = px(200.0);
            let card = popover_card(theme).w(menu_w).children(rows);
            let close = cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.ui.open = None;
                cx.notify();
            });
            let card = float("tor-more-menu", card, layout::CONTROL_H + 4.0, close);
            // Right-aligned under its button, as on the Anime List (#348).
            div().absolute().top_0().right_0().w(menu_w).child(card)
        });
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_SM))
            .px(px(PAGE_X))
            .child(search_field(theme, &self.ui.filter).w(px(FILTER_W)))
            .child(div().flex_1())
            .child(self.settings_button(theme, "tor-settings", cx))
            .child(div().relative().child(more).children(menu))
    }

    fn table_head(
        &mut self,
        theme: &Theme,
        shown: &Rc<Vec<i64>>,
        wide: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let picked = shown.iter().filter(|id| self.ui.selected.contains(id));
        let (some, all) = {
            let n = picked.count();
            (n > 0, n > 0 && n == shown.len())
        };
        let everything = shown.clone();
        let check = div()
            .id("tor-select-all")
            .w(px(CHECK_W))
            .flex_none()
            .flex()
            .justify_center()
            .cursor_pointer()
            .child(checkbox(theme, all, some))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.ui.selected.clear();
                if !all {
                    this.ui.selected.extend(everything.iter());
                }
                cx.notify();
            }));
        let (by, ascending) = self.ui.sort;
        let head = |column: Column, label: &'static str| {
            let on = by == column;
            div()
                .id(label)
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .cursor_pointer()
                .text_color(if on { theme.text } else { theme.text_faint })
                .hover(|s| s.text_color(theme.text_muted))
                .child(label)
                .when(on, |el| {
                    let glyph = if ascending {
                        Icon::ChevronUp
                    } else {
                        Icon::ChevronDown
                    };
                    el.child(icon(glyph).size(px(12.0)).text_color(theme.text_muted))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    let (by, ascending) = this.ui.sort;
                    // Numbers: the most first.
                    this.ui.sort = if by == column {
                        (column, !ascending)
                    } else {
                        (column, column == Column::Title)
                    };
                    cx.notify();
                }))
        };
        let title = div()
            .flex_1()
            .min_w_0()
            .flex()
            .child(head(Column::Title, "Title"));
        let columns: Vec<Div> = columns(wide)
            .map(|(column, label, w)| {
                div()
                    .w(px(*w))
                    .flex_none()
                    .flex()
                    .child(head(*column, label))
            })
            .collect();
        table_line(px(44.0))
            .mt(px(layout::SPACE_MD))
            .border_b_1()
            .border_color(hairline(0.08))
            .text_size(ui_size(layout::TEXT_SMALL))
            .child(check)
            .child(title)
            .children(columns)
            .child(div().w(px(ACTIONS_W)).flex_none())
    }

    fn group_heading(
        &self,
        theme: &Theme,
        group: Group,
        views: &[&View],
        cx: &mut Context<Self>,
    ) -> Div {
        let dot = match group {
            Group::Failed => Some(theme.danger),
            Group::OnHold => Some(theme.warning),
            _ => None,
        };
        let ids: Vec<i64> = views.iter().map(|v| v.row.id).collect();
        let every = (ids.len() > 1).then(|| {
            let buttons = group.actions().iter().copied().map(|action| {
                let ids = ids.clone();
                icon_button(theme, action.icon(), true)
                    .id(SharedString::from(format!(
                        "tor-all-{}-{action:?}",
                        group.label()
                    )))
                    .size(px(ACTION_W))
                    .tooltip(text_tooltip(format!("{} all", action.label())))
                    .on_click(cx.listener(move |this, _, _, cx| this.act(&ids, action, cx)))
            });
            action_slot().children(buttons)
        });
        div()
            .h(px(56.0))
            .pt(px(14.0))
            .pl(px(PAGE_X))
            .pr(px(PAGE_X))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_SM))
            .children(dot.map(|c| div().flex_none().size(px(7.0)).rounded_full().bg(c)))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(group.label()),
            )
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child(views.len().to_string()),
            )
            .child(div().flex_1())
            .children(every)
    }

    /// A press on a row: Ctrl adds it to the selection, Shift everything up to it. Without
    /// either it only does so while rows are selected.
    fn press(&mut self, id: i64, shown: &[i64], modifiers: Modifiers, box_: bool) {
        let at = |id: i64| shown.iter().position(|s| *s == id);
        let anchor = self.ui.anchor.and_then(at);
        if modifiers.shift
            && let (Some(a), Some(b)) = (anchor, at(id))
        {
            self.ui.selected.extend(&shown[a.min(b)..=a.max(b)]);
            return;
        }
        if box_ || modifiers.secondary() || !self.ui.selected.is_empty() {
            if !self.ui.selected.remove(&id) {
                self.ui.selected.insert(id);
            }
            self.ui.anchor = Some(id);
        }
    }

    fn row(
        &mut self,
        theme: &Theme,
        v: &View,
        shown: &Rc<Vec<i64>>,
        wide: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let r = &v.row;
        let id = r.id;
        let selected = self.ui.selected.contains(&id);
        let stale = self.is_stale(r, cx);
        let cover = self.cover(theme, r.media_id, id, cx);
        let (on_box, on_row) = (shown.clone(), shown.clone());
        let check = div()
            .id(row_id("check", id))
            .w(px(CHECK_W))
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(checkbox(theme, selected, false))
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                cx.stop_propagation();
                this.press(id, &on_box, ev.modifiers(), true);
                cx.notify();
            }));
        let title = div()
            .flex()
            .flex_row()
            .min_w_0()
            .font_weight(gpui::FontWeight::MEDIUM)
            .child(web_link(
                row_id("title", id),
                v.title.clone(),
                r.link.clone().unwrap_or_default(),
            ));
        let names = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(title)
            .child(
                div()
                    .truncate()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child(cut_text(v.subline.clone())),
            );
        let cells: Vec<Div> = columns(wide)
            .map(|(column, _, w)| {
                div()
                    .w(px(*w))
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .font_features(tabular())
                    .children(cell(theme, r, *column))
            })
            .collect();
        let buttons = r
            .group
            .actions()
            .iter()
            .copied()
            .filter(|a| r.takes(*a))
            .map(|action| {
                icon_button(theme, action.icon(), !stale)
                    .id(SharedString::from(format!("tor-act-{id}-{action:?}")))
                    .size(px(ACTION_W))
                    .when(!stale, |el| {
                        el.tooltip(text_tooltip(action.label()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.act(&[id], action, cx);
                            }))
                    })
            });
        table_line(px(ROW_H))
            .id(row_id("row", id))
            .border_b_1()
            .border_color(hairline(0.035))
            .text_size(ui_size(layout::TEXT_BODY))
            .map(|el| {
                if selected {
                    el.bg(theme.selected_bg())
                } else {
                    el.hover(|s| s.bg(wash(0.04)))
                }
            })
            .child(check)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(14.0))
                    .child(cover)
                    .child(names),
            )
            .children(
                cells
                    .into_iter()
                    .map(|c| if stale { c.opacity(0.45) } else { c }),
            )
            .child(action_slot().children(buttons))
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                this.press(id, &on_row, ev.modifiers(), false);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    let ids = if this.ui.selected.contains(&id) {
                        this.ui.selected.iter().copied().collect()
                    } else {
                        vec![id]
                    };
                    this.ui.menu = Some((ids, ev.position));
                    cx.notify();
                }),
            )
    }

    fn cover(
        &self,
        theme: &Theme,
        media_id: Option<AnimeId>,
        id: i64,
        cx: &mut Context<Self>,
    ) -> Div {
        let anime = media_id.and_then(|id| self.state.read(cx).anime(id).cloned());
        let image = anime.and_then(|a| poster_for(&self.state, &a, cx));
        div()
            .flex_none()
            .child(poster(theme, row_id("cover", id), image, ROW_THUMB_W))
    }

    /// The bar while rows are selected.
    fn selection_bar(
        &mut self,
        theme: &Theme,
        views: &[View],
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let of: Vec<&Row> = views
            .iter()
            .map(|v| &v.row)
            .filter(|r| self.ui.selected.contains(&r.id))
            .collect();
        let first = of.first()?;
        let mut summary = format!("{} selected", of.len());
        let size: u64 = of.iter().map(|r| r.size()).sum();
        if size > 0 {
            summary.push_str(&format!(" \u{b7} {}", format_size(size)));
        }
        let ids: Vec<i64> = of.iter().map(|r| r.id).collect();
        let action = first.group.actions()[0];
        // One button that means the same for all of them.
        let shared =
            (action != Action::Remove && of.iter().all(|r| r.takes(action))).then_some(action);
        let tool = |id: &'static str, glyph: Icon, hint: &'static str| {
            tool_button(theme, false)
                .id(id)
                .child(icon(glyph).size(px(14.0)).text_color(theme.text_muted))
                .tooltip(text_tooltip(hint))
        };
        let (acts, folders, removes, more) = (ids.clone(), ids.clone(), ids.clone(), ids);
        let bar = div()
            .id("tor-selection")
            .occlude()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .pl(px(14.0))
            .pr(px(6.0))
            .py(px(5.0))
            .rounded(px(layout::CARD_RADIUS))
            .bg(theme.float_bg())
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .child(
                div()
                    .mr(px(8.0))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(summary),
            )
            .children(shared.map(|action| {
                tool("tor-sel-act", action.icon(), action.label())
                    .on_click(cx.listener(move |this, _, _, cx| this.act(&acts, action, cx)))
            }))
            .child(
                tool("tor-sel-folder", Icon::Folder, "Open folder")
                    .on_click(cx.listener(move |this, _, _, cx| this.open_folders(&folders, cx))),
            )
            .child(tool("tor-sel-remove", Icon::Trash, "Remove").on_click(
                cx.listener(move |this, _, _, cx| this.act(&removes, Action::Remove, cx)),
            ))
            .child(tool("tor-sel-more", Icon::More, "More").on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.ui.menu = Some((more.clone(), ev.position));
                    cx.notify();
                }),
            ))
            .child(div().w(px(1.0)).h(px(18.0)).mx(px(4.0)).bg(hairline(0.10)))
            .child(
                tool_button(theme, false)
                    .id("tor-sel-clear")
                    .child(icon(Icon::Close).size(px(12.0)))
                    .child("Clear")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ui.selected.clear();
                        cx.notify();
                    })),
            );
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(18.0))
                .flex()
                .flex_row()
                .justify_center()
                .child(bar),
        )
    }
}

fn columns(wide: bool) -> impl Iterator<Item = &'static (Column, &'static str, f32)> {
    let shown =
        move |c: &&(Column, &str, f32)| wide || !matches!(c.0, Column::Size | Column::Seeds);
    COLUMNS.iter().filter(shown)
}

/// The action buttons slot at the right edge of a row or group heading, keeping all rows and
/// headings aligned.
fn action_slot() -> Div {
    div()
        .w(px(ACTIONS_W))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(ACTION_GAP))
}

/// A line of the table: its heading or a row.
fn table_line(height: gpui::Pixels) -> Div {
    div()
        .flex_none()
        .w_full()
        .h(height)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(GAP))
        .pl(px(ROW_PL))
        .pr(px(PAGE_X))
}

fn cell(theme: &Theme, r: &Row, column: Column) -> Option<AnyElement> {
    let text = |s: String| Some(div().child(s).into_any_element());
    match column {
        Column::Title => None,
        Column::Progress => {
            let p = r.progress()?;
            let bar = div()
                .w(px(BAR_W))
                .h(px(5.0))
                .flex_none()
                .rounded_full()
                .bg(ink(0.08))
                .relative()
                .overflow_hidden()
                .child(eased_fill(row_id("progress", r.id), p, theme.accent));
            let percent = div()
                .flex_1()
                .text_right()
                .child(format!("{}%", (p * 100.0).floor()));
            Some(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(bar)
                    .child(percent)
                    .into_any_element(),
            )
        }
        Column::Speed => match (&r.error, r.group) {
            (_, Group::Failed) => None,
            (Some(e), _) => {
                let mark = icon(Icon::Warning).size(px(14.0)).text_color(theme.warning);
                Some(
                    div()
                        .id(row_id("error", r.id))
                        .child(mark)
                        .tooltip(text_tooltip(e.clone()))
                        .into_any_element(),
                )
            }
            (None, Group::Seeding) => {
                speed(theme, "\u{2191}", r.up()).map(|s| s.into_any_element())
            }
            (None, _) => speed(theme, "\u{2193}", r.down()).map(|s| s.into_any_element()),
        },
        Column::Left => text(time_left(r.left()?)),
        Column::Size => (r.size() > 0).then(|| text(format_size(r.size())))?,
        Column::Seeds => text(r.seeds()?.max(0).to_string()),
    }
}

/// Short, readable failure reason for a row's subline; `None` when nothing specific is known.
fn short_error(raw: &str) -> Option<String> {
    let first = raw.lines().map(str::trim).find(|l| !l.is_empty())?;
    let lower = first.to_ascii_lowercase();
    if lower == "error" {
        return None;
    }
    let mapped = if lower.contains("disk is full")
        || lower.contains("no space left")
        || lower.contains("not enough space")
    {
        "Disk full"
    } else if lower.contains("permission denied") || lower.contains("access is denied") {
        "Permission denied"
    } else if lower.contains("moved or deleted") || lower.contains("no such file or directory") {
        "Files missing"
    } else if lower.starts_with("invalid destination:") {
        "Invalid destination"
    } else if lower.starts_with("invalid torrent file:") {
        "Invalid torrent file"
    } else if lower.starts_with("invalid file name:") {
        "Invalid file name"
    } else if lower.starts_with("duplicate file:") {
        "Duplicate file"
    } else if lower.contains("404 not found")
        || lower.contains("status 404")
        || lower.contains("http 404")
    {
        "Torrent file not found"
    } else {
        return Some(first.trim_end_matches('.').to_owned());
    };
    Some(mapped.to_owned())
}

/// The line under a row's title: keeps the episode and replaces the group and resolution with
/// the short error while failed (when a reason is known).
fn row_subline(
    group: Group,
    error: Option<&str>,
    episode: &str,
    release_group: &str,
    resolution: &str,
) -> String {
    if group == Group::Failed
        && let Some(reason) = error.and_then(short_error)
    {
        return if episode.is_empty() {
            reason
        } else {
            format!("{episode} \u{b7} {reason}")
        };
    }
    [episode, release_group, resolution]
        .into_iter()
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_torrent::clients::{ClientTorrent, TorrentStatus};
    use seiton_torrent::download::{DownloadRequest, DownloadState};

    #[test]
    fn time_left_is_rounded_up() {
        let text = [1, 60, 61, 3600, 7800, 86_400, 200_000].map(time_left);
        assert_eq!(
            text,
            ["1 min", "1 min", "2 min", "1 h", "2 h 10 min", "1 d", "2 d"]
        );
    }

    #[test]
    fn short_error_maps_known_errors_and_takes_first_line() {
        assert_eq!(
            short_error("The disk is full.").as_deref(),
            Some("Disk full")
        );
        assert_eq!(
            short_error("No space left on device (os error 28)").as_deref(),
            Some("Disk full")
        );
        assert_eq!(
            short_error("Invalid destination: C:\\Windows\\System32").as_deref(),
            Some("Invalid destination")
        );
        assert_eq!(
            short_error("Invalid torrent file: unexpected EOF").as_deref(),
            Some("Invalid torrent file")
        );
        assert_eq!(
            short_error("The files were moved or deleted.").as_deref(),
            Some("Files missing")
        );
        assert_eq!(
            short_error("The torrent file could not be read: 404 Not Found").as_deref(),
            Some("Torrent file not found")
        );
        assert_eq!(
            short_error("Server returned HTTP 404.").as_deref(),
            Some("Torrent file not found")
        );
        // Bare "404" in a hash or size must not be mistaken for HTTP 404.
        assert_eq!(
            short_error("Hash 4041234 rejected (4040 bytes)").as_deref(),
            Some("Hash 4041234 rejected (4040 bytes)")
        );
        assert_eq!(
            short_error("Permission denied (os error 13)").as_deref(),
            Some("Permission denied")
        );
        assert_eq!(
            short_error("Tracker offline.\nMore details here").as_deref(),
            Some("Tracker offline")
        );
        assert_eq!(short_error("Error"), None);
        assert_eq!(short_error("   "), None);
    }

    #[test]
    fn failed_row_subline_keeps_episode_and_returns_after_retry() {
        let normal = "Ep 2 \u{b7} Erai-raws \u{b7} 1080p";
        let line = |d: &DownloadRequest, t: Option<&ClientTorrent>, ep: &str| {
            let list: Vec<ClientTorrent> = t.cloned().into_iter().collect();
            let row = rows(std::slice::from_ref(d), |_| Some(&list), 1_000_000).remove(0);
            row_subline(row.group, row.error.as_deref(), ep, "Erai-raws", "1080p")
        };

        // Failed job with a known error keeps its episode and replaces group/resolution.
        let mut job = DownloadRequest {
            id: 1,
            state: DownloadState::Failed,
            client: ClientKind::Builtin,
            info_hash: Some("a".repeat(40)),
            last_error: Some("The disk is full.".into()),
            ..Default::default()
        };
        assert_eq!(line(&job, None, "Ep 2"), "Ep 2 \u{b7} Disk full");
        assert_eq!(line(&job, None, ""), "Disk full");

        // Failed job without a reason keeps the normal line.
        job.last_error = None;
        assert_eq!(line(&job, None, "Ep 2"), normal);

        // Errored transfer with a client reason keeps its episode; generic "Error" keeps normal.
        let handed = DownloadRequest {
            state: DownloadState::HandedOff,
            ..job.clone()
        };
        let mut transfer = ClientTorrent {
            name: String::new(),
            hash: "a".repeat(40),
            size: 10,
            progress: 0.4,
            download_speed: 0,
            upload_speed: 0,
            eta: 0,
            seeds: 0,
            status: TorrentStatus::Downloading,
            error: Some("Files missing".into()),
            content_path: String::new(),
        };
        assert_eq!(
            line(&handed, Some(&transfer), "Ep 10"),
            "Ep 10 \u{b7} Files missing"
        );
        transfer.error = Some("Error".into());
        assert_eq!(line(&handed, Some(&transfer), "Ep 2"), normal);

        // After a retry (queued or downloading again), the normal line returns.
        job.state = DownloadState::Queued;
        job.last_error = Some("The disk is full.".into());
        assert_eq!(line(&job, None, "Ep 2"), normal);
        transfer.error = None;
        assert_eq!(line(&handed, Some(&transfer), "Ep 2"), normal);
    }

    #[test]
    fn view_name_appends_only_the_episode() {
        let row = rows(
            &[DownloadRequest {
                id: 1,
                state: DownloadState::Failed,
                client: ClientKind::Builtin,
                last_error: Some("The disk is full.".into()),
                ..Default::default()
            }],
            |_| None,
            1_000_000,
        )
        .remove(0);
        let view = |title: &str, episode: &str, subline: &str| View {
            row: row.clone(),
            title: title.to_owned().into(),
            episode: episode.to_owned().into(),
            subline: subline.to_owned().into(),
        };
        assert_eq!(
            view("Frieren", "Ep 5", "Ep 5 \u{b7} Erai-raws \u{b7} 1080p").name(),
            "Frieren Ep 5"
        );
        assert_eq!(
            view("Some release", "", "Erai-raws \u{b7} 1080p").name(),
            "Some release"
        );
        assert_eq!(view("Some release", "", "Disk full").name(), "Some release");
    }
}
