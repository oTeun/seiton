//! Anime List power features: multi-selection (MEDIA-06/07), configurable click actions
//! (LIST-15), the batch edit / search links / external links menus (MEDIA-05/06, SET-APP-06),
//! copying titles and links (MEDIA-07), Markdown export (LIST-16) and the batch input dialog.

use gpui::{
    AnyElement, AppContext as _, Context, Div, ElementId, Entity, InteractiveElement as _,
    IntoElement as _, ParentElement as _, PathPromptOptions, Pixels, Point, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, anchored, deferred, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::{InputEvent, InputState, TextareaState};
use seiton_core::batch::{BatchEdit, apply_batch, common_value};
use seiton_core::links::{ExternalLink, parse_external_links, search_links};
use seiton_core::{AnimeId, FuzzyDate, ListGroup};
use seiton_store::settings::ListAction;
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::calendar::{CalendarView, calendar};
use seiton_ui::dialog::{dialog_body, dialog_card, dialog_title, modal};
use seiton_ui::frost::frosted;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::text_input;
use seiton_ui::menu::{float, menu_heading, menu_row, menu_separator, popover_card};
use seiton_ui::theme::{Theme, layout};

use super::columns::Column;
use super::list::visible_rows;
use super::selection::Selection;
use crate::date_picker::{PickFn, wire_calendar};
use crate::nav::Page;
use crate::shell::{ContextMenu, Shell};
use crate::state::AppState;

/// Which submenu of the anime context menu is shown in place of the root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuSub {
    Search,
    External,
    BatchEdit,
    BatchScore,
    BatchStatus,
    /// Calendar for "Date started" / "Date completed".
    BatchDate {
        completed: bool,
    },
}

impl MenuSub {
    fn parent(self) -> Option<MenuSub> {
        match self {
            MenuSub::BatchScore | MenuSub::BatchStatus | MenuSub::BatchDate { .. } => {
                Some(MenuSub::BatchEdit)
            }
            _ => None,
        }
    }
}

/// Date picker key of the batch edit calendar.
const BATCH_DATE: &str = "batch-date";

/// The started (or completed) date all `rows` share, for the batch calendar.
fn batch_date(rows: &[std::sync::Arc<crate::state::Row>], completed: bool) -> Option<FuzzyDate> {
    common_value(rows.iter().map(|r| {
        if completed {
            r.entry.completed_at
        } else {
            r.entry.started_at
        }
    }))
}

/// Text input dialogs of the batch edit menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchInput {
    Episode,
    Notes,
}

/// List page UI state (lives in `PageState`).
pub struct ListUi {
    pub selection: Selection,
    /// Column whose header was right-clicked (for Move left/right).
    pub column_target: Option<Column>,
    pub menu_sub: Option<MenuSub>,
    /// Open batch input dialog and the entries it applies to.
    pub batch: Option<(BatchInput, Vec<AnimeId>)>,
    pub batch_field: Entity<InputState>,
    /// SET-APP-06 editor.
    pub links: Entity<TextareaState>,
}

impl ListUi {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let batch_field = super::text_field(window, cx, "");
        cx.subscribe_in(&batch_field, window, |this, _, ev: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.confirm_batch_input(cx);
            }
        })
        .detach();
        // `rows(n)` alone only sets a one-line minimum height; auto-grow reserves the rows and
        // grows with the text up to the cap, then scrolls (#36).
        let links = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(8, 24)
                .placeholder("Name|https://example.com")
        });
        // Settings > Anime List: saved when the editor loses focus (#36).
        super::settings::bind_text_area(window, cx, &links, |this, text, _, cx| {
            if this.state.read(cx).settings.list.external_links == text {
                return;
            }
            let n = parse_external_links(&text)
                .iter()
                .filter(|l| matches!(l, ExternalLink::Link { .. }))
                .count();
            this.update_settings(cx, |s| s.list.external_links = text);
            this.state.update(cx, |s, cx| {
                s.flash(format!("External links saved ({n})."), false);
                cx.notify();
            });
        });
        Self {
            selection: Selection::default(),
            column_target: None,
            menu_sub: None,
            batch: None,
            batch_field,
            links,
        }
    }

    /// Load the external links text into the editor (Settings opened).
    pub fn sync_links(&self, text: &str, window: &mut Window, cx: &mut Context<Shell>) {
        let text = text.to_owned();
        self.links.update(cx, |i, cx| i.set_value(text, window, cx));
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl AppState {
    /// Apply a batch edit to every entry in `ids` through the local-first edit path (each
    /// change goes into the offline update queue); reloads the list once.
    pub fn apply_batch(&mut self, ids: &[AnimeId], edit: &BatchEdit, cx: &mut Context<Self>) {
        let today = Self::today();
        let offset = chrono::Local::now().offset().local_minus_utc();
        let now = Self::now();
        let mut changed = 0;
        let mut error = None;
        for &id in ids {
            let Some(row) = self.row(id).cloned() else {
                continue;
            };
            let updated = if row.entry.updated_at > 0 {
                seiton_core::date::local_today(row.entry.updated_at, offset)
            } else {
                FuzzyDate::EMPTY
            };
            let Some(e) = apply_batch(edit, &row.anime, &row.entry, today, updated) else {
                continue;
            };
            match self.services.store.apply_edit(id, &e, now) {
                Ok(_) => {
                    self.services.sync.queue_changed(id);
                    changed += 1;
                }
                Err(err) => error = Some(err.to_string()),
            }
        }
        if changed > 0 {
            self.reload_list();
        }
        match error {
            Some(e) => self.flash(format!("Could not save: {e}"), true),
            None => self.flash(
                format!("Updated {}.", plural(changed, "entry", "entries")),
                false,
            ),
        }
        cx.notify();
    }
}

impl Shell {
    /// Ids of the list page's rows as displayed (empty on other pages).
    pub(crate) fn current_list_ids(&self, cx: &Context<Self>) -> Vec<AnimeId> {
        let state = self.state.read(cx);
        match state.page() {
            Page::AnimeList(group) => visible_rows(state, group, &self.filter)
                .iter()
                .map(|r| r.anime.id)
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The selected entries among those shown, or the single selected entry.
    pub(crate) fn selected_ids(&self, cx: &Context<Self>) -> Vec<AnimeId> {
        let order = self.current_list_ids(cx);
        let ids = self.pages.list.selection.in_order(&order);
        if ids.is_empty() {
            self.selected.into_iter().collect()
        } else {
            ids
        }
    }

    /// Row click with Ctrl (`toggle`) / Shift (`range`) (MEDIA-06).
    pub(crate) fn list_click(
        &mut self,
        id: AnimeId,
        toggle: bool,
        range: bool,
        cx: &mut Context<Self>,
    ) {
        let order = self.current_list_ids(cx);
        self.pages.list.selection.click(id, toggle, range, &order);
        self.selected = Some(id);
        cx.notify();
    }

    /// Ctrl+A on the list.
    pub(crate) fn select_all(&mut self, cx: &mut Context<Self>) {
        let order = self.current_list_ids(cx);
        if order.is_empty() {
            return;
        }
        self.pages.list.selection.select_all(&order);
        if self.selected.is_none_or(|id| !order.contains(&id)) {
            self.selected = order.first().copied();
        }
        cx.notify();
    }

    /// MEDIA-07: invert the selection among the rows shown.
    pub(crate) fn invert_selection(&mut self, cx: &mut Context<Self>) {
        let order = self.current_list_ids(cx);
        if self.pages.list.selection.is_empty()
            && let Some(id) = self.selected
        {
            self.pages.list.selection.set_single(id);
        }
        self.pages.list.selection.invert(&order);
        self.selected = self.pages.list.selection.in_order(&order).first().copied();
        cx.notify();
    }

    /// LIST-15: run a configured click action on an entry.
    pub(crate) fn run_list_action(
        &mut self,
        action: ListAction,
        id: AnimeId,
        cx: &mut Context<Self>,
    ) {
        match action {
            ListAction::Nothing => {}
            ListAction::EditDetails | ListAction::Info => self.open_details(id, cx),
            ListAction::OpenFolder => self.state.update(cx, |s, cx| s.open_folder(id, cx)),
            ListAction::PlayNext => self.state.update(cx, |s, cx| s.play_next(id, cx)),
            ListAction::AnimePage => cx.open_url(&id.anilist_url()),
        }
    }

    /// MEDIA-07: copy the titles (or AniList links) of `ids`, one per line.
    pub(crate) fn copy_entries(&mut self, ids: &[AnimeId], links: bool, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let lines: Vec<String> = ids
            .iter()
            .filter_map(|&id| {
                let anime = state
                    .row(id)
                    .map(|r| r.anime.clone())
                    .or_else(|| self.pages.search.anime(id))?;
                Some(if links {
                    anime.url()
                } else {
                    state.row(id).map_or_else(
                        || state.title_of(&anime).to_string(),
                        |r| r.title.to_string(),
                    )
                })
            })
            .collect();
        if lines.is_empty() {
            return;
        }
        let n = lines.len();
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(lines.join("\n")));
        let what = if links {
            plural(n, "link", "links")
        } else {
            plural(n, "title", "titles")
        };
        self.state.update(cx, |s, cx| {
            s.flash(format!("Copied {what}."), false);
            cx.notify();
        });
    }

    /// Ctrl+C: titles of the selection.
    pub(crate) fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let ids = self.selected_ids(cx);
        self.copy_entries(&ids, false, cx);
    }

    fn batch(&mut self, ids: Vec<AnimeId>, edit: BatchEdit, cx: &mut Context<Self>) {
        self.menu = None;
        self.pages.list.menu_sub = None;
        self.state
            .update(cx, |s, cx| s.apply_batch(&ids, &edit, cx));
    }

    fn open_batch_input(
        &mut self,
        kind: BatchInput,
        ids: Vec<AnimeId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        self.pages.list.menu_sub = None;
        let state = self.state.read(cx);
        let rows: Vec<_> = ids
            .iter()
            .filter_map(|&id| state.row(id).cloned())
            .collect();
        let value = match kind {
            BatchInput::Episode => common_value(rows.iter().map(|r| r.entry.progress))
                .map(|v| v.to_string())
                .unwrap_or_default(),
            BatchInput::Notes => {
                let first = rows
                    .first()
                    .map(|r| r.entry.notes.clone())
                    .unwrap_or_default();
                if rows.iter().all(|r| r.entry.notes == first) {
                    first
                } else {
                    String::new()
                }
            }
        };
        self.pages
            .list
            .batch_field
            .update(cx, |i, cx| i.set_value(value, window, cx));
        self.pages.list.batch = Some((kind, ids));
        self.pages
            .list
            .batch_field
            .update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    fn confirm_batch_input(&mut self, cx: &mut Context<Self>) {
        let Some((kind, ids)) = self.pages.list.batch.clone() else {
            return;
        };
        let text = self.pages.list.batch_field.read(cx).value().to_string();
        let edit = match kind {
            BatchInput::Episode => match text.trim().parse::<u32>() {
                Ok(n) => BatchEdit::Episode(n),
                Err(_) => {
                    self.state.update(cx, |s, cx| {
                        s.flash("Enter a number of episodes.", true);
                        cx.notify();
                    });
                    return;
                }
            },
            BatchInput::Notes => BatchEdit::Notes(text),
        };
        self.pages.list.batch = None;
        self.batch(ids, edit, cx);
    }

    /// LIST-16: write the whole list as Markdown into a chosen folder.
    pub(crate) fn export_markdown(&mut self, cx: &mut Context<Self>) {
        self.select_open = None;
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select Export Location".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.state.update(cx, |s, cx| {
                    let items: Vec<_> = s
                        .rows
                        .iter()
                        .map(|r| seiton_core::export::ExportItem {
                            title: r.title.to_string(),
                            status: r.entry.status,
                            progress: r.entry.progress,
                            total: r.anime.total_episodes(),
                        })
                        .collect();
                    let path = dir.join(seiton_core::export::markdown_file_name(AppState::now()));
                    match std::fs::write(&path, seiton_core::export::list_markdown(&items)) {
                        Ok(()) => s.flash(format!("Exported list to {}.", path.display()), false),
                        Err(e) => s.flash(
                            format!("Could not export list to {}: {e}", path.display()),
                            true,
                        ),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn external_links(&self, cx: &Context<Self>) -> Vec<ExternalLink> {
        parse_external_links(&self.state.read(cx).settings.list.external_links)
    }

    /// The list toolbar's "More" menu: export, selection, external links.
    pub(crate) fn list_more_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let open = self.select_open == Some("list-more");
        let links = self.external_links(cx);
        div()
            .relative()
            .child(
                seiton_ui::button::icon_button(theme, Icon::More, true)
                    .id("list-more")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.select_open = if this.select_open == Some("list-more") {
                            None
                        } else {
                            Some("list-more")
                        };
                        cx.notify();
                    })),
            )
            .when(open, |el| {
                let item = |key: String, label: SharedString| {
                    menu_row(theme, false)
                        .id(ElementId::from(SharedString::from(key)))
                        .child(label)
                };
                let mut card = popover_card(theme)
                    .w(px(240.0))
                    .child(
                        item("more-export".into(), "Export as Markdown...".into())
                            .on_click(cx.listener(|this, _, _, cx| this.export_markdown(cx))),
                    )
                    .child(menu_separator())
                    .child(
                        item("more-select-all".into(), "Select all".into()).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.select_open = None;
                                this.select_all(cx);
                            },
                        )),
                    )
                    .child(
                        item("more-invert".into(), "Invert selection".into()).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.select_open = None;
                                this.invert_selection(cx);
                            }),
                        ),
                    );
                if !links.is_empty() {
                    card = card
                        .child(menu_separator())
                        .child(menu_heading(theme, "External links"));
                    for (i, link) in links.into_iter().enumerate() {
                        card = match link {
                            ExternalLink::Separator => card.child(menu_separator()),
                            ExternalLink::Link { name, url } => {
                                card.child(item(format!("more-link-{i}"), name.into()).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.select_open = None;
                                        cx.open_url(&url);
                                        cx.notify();
                                    }),
                                ))
                            }
                        };
                    }
                }
                el.child(float(
                    "list-more-menu",
                    card,
                    34.0,
                    Shell::dismiss_select(cx),
                ))
            })
    }

    /// Whether the context menu for `anime` acts on a multi-selection.
    fn batch_menu(&self, anime: AnimeId, cx: &Context<Self>) -> bool {
        matches!(self.state.read(cx).page(), Page::AnimeList(_))
            && self.pages.list.selection.len() > 1
            && self.pages.list.selection.contains(anime)
    }

    /// Extra rows of the single-anime context menu: search links, external links, copy.
    pub(crate) fn menu_extra_rows(
        &self,
        card: Div,
        theme: &Theme,
        id: AnimeId,
        cx: &mut Context<Self>,
    ) -> Div {
        let sub = |key: &'static str, label: &'static str, to: MenuSub, cx: &mut Context<Self>| {
            menu_row(theme, false)
                .id(key)
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().w(px(14.0)))
                        .child(label),
                )
                .child(
                    icon(Icon::ChevronRight)
                        .size(px(14.0))
                        .text_color(theme.text_muted),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pages.list.menu_sub = Some(to);
                    cx.notify();
                }))
        };
        let copy = |key: &'static str, label: &'static str, links: bool, cx: &mut Context<Self>| {
            menu_row(theme, false)
                .id(key)
                .child(div().w(px(14.0)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    this.copy_entries(&[id], links, cx);
                }))
        };
        let has_links = !self.external_links(cx).is_empty();
        card.child(menu_separator())
            .child(sub("menu-search-on", "Search on", MenuSub::Search, cx))
            .when(has_links, |el| {
                el.child(sub(
                    "menu-external",
                    "External links",
                    MenuSub::External,
                    cx,
                ))
            })
            .child(copy("menu-copy-title", "Copy title", false, cx))
            .child(copy("menu-copy-link", "Copy link", true, cx))
    }

    /// A submenu or the batch menu replacing the root context menu, when one applies.
    pub(crate) fn list_menu_override(
        &self,
        menu: &ContextMenu,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let sub = self.pages.list.menu_sub;
        let batch = self.batch_menu(menu.anime, cx);
        if sub.is_none() && !batch {
            return None;
        }
        let theme = Theme::of(cx).clone();
        let card = match sub {
            None => self.batch_root(&theme, cx),
            Some(s) => self.submenu(&theme, s, menu.anime, cx),
        };
        Some(Self::mount_menu(menu.position, card, cx))
    }

    fn row(theme: &Theme, key: String, label: impl Into<SharedString>) -> gpui::Stateful<Div> {
        menu_row(theme, false)
            .id(ElementId::from(SharedString::from(key)))
            .child(div().w(px(14.0)))
            .child(label.into())
    }

    fn batch_root(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let ids = self.selected_ids(cx);
        let n = ids.len();
        let (a, b, c, d) = (ids.clone(), ids.clone(), ids.clone(), ids);
        popover_card(theme)
            .w(px(220.0))
            .child(menu_heading(theme, &format!("{n} selected")))
            .child(
                menu_row(theme, false)
                    .id("batch-edit")
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                icon(Icon::Settings)
                                    .size(px(14.0))
                                    .text_color(theme.text_muted),
                            )
                            .child("Edit"),
                    )
                    .child(
                        icon(Icon::ChevronRight)
                            .size(px(14.0))
                            .text_color(theme.text_muted),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pages.list.menu_sub = Some(MenuSub::BatchEdit);
                        cx.notify();
                    })),
            )
            .child(menu_separator())
            .child(
                Self::row(theme, "batch-copy-titles".into(), "Copy titles").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.menu = None;
                        this.copy_entries(&a, false, cx);
                    },
                )),
            )
            .child(
                Self::row(theme, "batch-copy-links".into(), "Copy links").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.menu = None;
                        this.copy_entries(&b, true, cx);
                    },
                )),
            )
            .child(menu_separator())
            .child(
                Self::row(theme, "batch-invert".into(), "Invert selection").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.menu = None;
                        this.invert_selection(cx);
                    },
                )),
            )
            .child(
                Self::row(theme, "batch-play".into(), "Play next episode").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.menu = None;
                        if let Some(&id) = c.first() {
                            this.state.update(cx, |s, cx| s.play_next(id, cx));
                        }
                    },
                )),
            )
            .child(
                Self::row(theme, "batch-clear".into(), "Clear selection").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.menu = None;
                        this.pages.list.selection.clear();
                        this.selected = d.first().copied();
                        cx.notify();
                    },
                )),
            )
    }

    fn submenu(&self, theme: &Theme, sub: MenuSub, anime: AnimeId, cx: &mut Context<Self>) -> Div {
        let parent = sub.parent();
        let mut card = popover_card(theme).w(px(240.0)).child(
            menu_row(theme, false)
                .id("menu-back")
                .child(
                    icon(Icon::ChevronLeft)
                        .size(px(14.0))
                        .text_color(theme.text_muted),
                )
                .child("Back")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pages.list.menu_sub = parent;
                    cx.notify();
                })),
        );
        card = card.child(menu_separator());
        let ids = if self.batch_menu(anime, cx) {
            self.selected_ids(cx)
        } else {
            vec![anime]
        };
        let state = self.state.read(cx);
        let rows: Vec<_> = ids
            .iter()
            .filter_map(|&id| state.row(id).cloned())
            .collect();
        match sub {
            MenuSub::Search => {
                card = card.child(menu_heading(theme, "Search on"));
                let found = state
                    .row(anime)
                    .map(|r| (r.anime.clone(), r.title.to_string()))
                    .or_else(|| {
                        self.pages
                            .search
                            .anime(anime)
                            .or_else(|| self.pages.anime.anime(anime))
                            .map(|a| (a.clone(), state.title_of(&a).to_string()))
                    });
                if let Some((a, title)) = found {
                    for (i, link) in search_links(&title, &a).into_iter().enumerate() {
                        let url = link.url;
                        card = card.child(
                            Self::row(theme, format!("search-link-{i}"), link.name).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.menu = None;
                                    this.pages.list.menu_sub = None;
                                    cx.open_url(&url);
                                    cx.notify();
                                }),
                            ),
                        );
                    }
                }
            }
            MenuSub::External => {
                card = card.child(menu_heading(theme, "External links"));
                for (i, link) in self.external_links(cx).into_iter().enumerate() {
                    card = match link {
                        ExternalLink::Separator => card.child(menu_separator()),
                        ExternalLink::Link { name, url } => {
                            card.child(Self::row(theme, format!("ext-link-{i}"), name).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.menu = None;
                                    this.pages.list.menu_sub = None;
                                    cx.open_url(&url);
                                    cx.notify();
                                }),
                            ))
                        }
                    };
                }
            }
            MenuSub::BatchEdit => {
                let edit = |key: &'static str,
                            label: &'static str,
                            e: BatchEdit,
                            ids: Vec<AnimeId>,
                            cx: &mut Context<Self>| {
                    Self::row(theme, key.into(), label).on_click(
                        cx.listener(move |this, _, _, cx| this.batch(ids.clone(), e.clone(), cx)),
                    )
                };
                let pick_date = |key: &'static str,
                                 completed: bool,
                                 rows: &[std::sync::Arc<crate::state::Row>],
                                 cx: &mut Context<Self>| {
                    let around = batch_date(rows, completed).unwrap_or_default();
                    Self::row(theme, key.into(), "Pick a date...").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.pages.list.menu_sub = Some(MenuSub::BatchDate { completed });
                            this.dates.open_at(
                                BATCH_DATE,
                                CalendarView::around(around, AppState::today()),
                            );
                            cx.notify();
                        },
                    ))
                };
                card = card
                    .child(menu_heading(theme, "Date started"))
                    .child(edit(
                        "batch-start-clear",
                        "Clear",
                        BatchEdit::ClearStarted,
                        ids.clone(),
                        cx,
                    ))
                    .child(edit(
                        "batch-start-airing",
                        "Set to date started airing",
                        BatchEdit::StartedFromAiring,
                        ids.clone(),
                        cx,
                    ))
                    .child(pick_date("batch-start-pick", false, &rows, cx))
                    .child(menu_heading(theme, "Date completed"))
                    .child(edit(
                        "batch-done-clear",
                        "Clear",
                        BatchEdit::ClearCompleted,
                        ids.clone(),
                        cx,
                    ))
                    .child(edit(
                        "batch-done-airing",
                        "Set to date finished airing",
                        BatchEdit::CompletedFromAiring,
                        ids.clone(),
                        cx,
                    ))
                    .child(edit(
                        "batch-done-updated",
                        "Set to last updated",
                        BatchEdit::CompletedFromLastUpdate,
                        ids.clone(),
                        cx,
                    ))
                    .child(pick_date("batch-done-pick", true, &rows, cx))
                    .child(menu_separator());
                for (key, label, kind) in [
                    ("batch-episode", "Episode...", BatchInput::Episode),
                    ("batch-notes", "Notes...", BatchInput::Notes),
                ] {
                    let ids = ids.clone();
                    card = card.child(Self::row(theme, key.into(), label).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.open_batch_input(kind, ids.clone(), window, cx)
                        },
                    )));
                }
                for (key, label, to) in [
                    ("batch-score", "Score", MenuSub::BatchScore),
                    ("batch-status", "Status", MenuSub::BatchStatus),
                ] {
                    card = card.child(
                        menu_row(theme, false)
                            .id(key)
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(10.0))
                                    .child(div().w(px(14.0)))
                                    .child(label),
                            )
                            .child(
                                icon(Icon::ChevronRight)
                                    .size(px(14.0))
                                    .text_color(theme.text_muted),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pages.list.menu_sub = Some(to);
                                cx.notify();
                            })),
                    );
                }
            }
            MenuSub::BatchDate { completed } => {
                let selected = batch_date(&rows, completed).unwrap_or_default();
                let today = AppState::today();
                let view = self
                    .dates
                    .view(BATCH_DATE)
                    .unwrap_or_else(|| CalendarView::around(selected, today));
                let on_pick: PickFn<Self> = std::rc::Rc::new(move |this, d, _, cx| {
                    let edit = if completed {
                        BatchEdit::SetCompleted(d)
                    } else {
                        BatchEdit::SetStarted(d)
                    };
                    this.batch(ids.clone(), edit, cx)
                });
                card = card
                    .child(menu_heading(
                        theme,
                        if completed {
                            "Date completed"
                        } else {
                            "Date started"
                        },
                    ))
                    .child(div().px(px(4.0)).child(calendar(
                        theme,
                        view,
                        selected,
                        today,
                        false,
                        |el, action| {
                            wire_calendar(
                                el,
                                action,
                                |this: &mut Self| &mut this.dates,
                                on_pick.clone(),
                                cx,
                            )
                        },
                    )));
            }
            MenuSub::BatchScore => {
                let common = common_value(rows.iter().map(|r| r.entry.score));
                card = card.child(menu_heading(theme, "Score"));
                for (v, label) in state.score_format().steps() {
                    let ids = ids.clone();
                    card = card.child(
                        menu_row(theme, common == Some(v))
                            .id(ElementId::from(SharedString::from(format!(
                                "batch-score-{v}"
                            ))))
                            .child(div().w(px(14.0)))
                            .child(if v == 0 {
                                "No score".to_string()
                            } else {
                                label
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.batch(ids.clone(), BatchEdit::Score(v), cx)
                            })),
                    );
                }
            }
            MenuSub::BatchStatus => {
                let common = common_value(rows.iter().map(|r| r.entry.status.group()));
                card = card.child(menu_heading(theme, "Status"));
                for group in ListGroup::ALL {
                    let ids = ids.clone();
                    card = card.child(
                        menu_row(theme, common == Some(group))
                            .id(ElementId::from(SharedString::from(format!(
                                "batch-status-{}",
                                group.name()
                            ))))
                            .child(div().w(px(14.0)))
                            .child(group.name())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.batch(ids.clone(), BatchEdit::Status(group.status()), cx)
                            })),
                    );
                }
            }
        }
        card
    }

    /// The same floating layer as the root context menu.
    fn mount_menu(position: Point<Pixels>, card: Div, cx: &mut Context<Self>) -> AnyElement {
        deferred(
            anchored()
                .position(position)
                .snap_to_window_with_margin(px(8.0))
                .child(
                    div()
                        .id("anime-menu")
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            this.pages.list.menu_sub = None;
                            cx.notify();
                        }))
                        .child(frosted(layout::CARD_RADIUS, card)),
                ),
        )
        .priority(1)
        .into_any_element()
    }

    /// Batch "Episode..." / "Notes..." dialog.
    pub(crate) fn render_batch_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (kind, ids) = self.pages.list.batch.clone()?;
        let theme = Theme::of(cx).clone();
        let (title, hint) = match kind {
            BatchInput::Episode => ("Edit episodes watched", "Episodes watched for"),
            BatchInput::Notes => ("Edit notes", "Notes for"),
        };
        let body = format!("{hint} {}.", plural(ids.len(), "entry", "entries"));
        let card =
            dialog_card(&theme)
                .id("batch-card")
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.pages.list.batch = None;
                    cx.notify();
                }))
                .child(dialog_title(&theme, title))
                .child(dialog_body(&theme, body))
                .child(text_input(&theme, &self.pages.list.batch_field))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap(px(8.0))
                        .child(btn_ghost(&theme, "Cancel").id("batch-cancel").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.pages.list.batch = None;
                                cx.notify();
                            }),
                        ))
                        .child(
                            btn_primary(&theme, "Save").id("batch-ok").on_click(
                                cx.listener(|this, _, _, cx| this.confirm_batch_input(cx)),
                            ),
                        ),
                );
        Some(modal(
            "batch-input",
            window.viewport_size(),
            div().child(card),
        ))
    }
}
