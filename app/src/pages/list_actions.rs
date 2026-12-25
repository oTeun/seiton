//! Collection power features: multi-selection commands (MEDIA-06/07), the batch edit and
//! search links menus (MEDIA-05/06), copying titles and links (MEDIA-07), Markdown export
//! (LIST-16) and the batch input dialog. The click rules live in `anime_item.rs` (#104); the
//! old configurable click actions (LIST-15) are gone.

use gpui::{
    AnyElement, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Pixels, Point, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, anchored, deferred, div, px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_core::batch::{BatchEdit, apply_batch, common_value};
use seiton_core::links::search_links;
use seiton_core::{AnimeId, FuzzyDate, ListGroup};
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::calendar::{CalendarView, calendar};
use seiton_ui::dialog::{dialog_card, dialog_title, modal};
use seiton_ui::frost::frosted;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::text_input;
use seiton_ui::menu::{
    menu_heading, menu_list, menu_row, menu_row_danger, menu_separator, popover_card,
};
use seiton_ui::score::score_text;
use seiton_ui::theme::{Theme, layout};

use super::anime_item::{Collections, ItemHost as _};
use super::menu_items::join_sections;
use crate::date_picker::{PickFn, wire_calendar};
use crate::shell::{ContextMenu, Shell};
use crate::state::AppState;

/// Which submenu of the anime context menu is shown in place of the root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuSub {
    Status,
    Score,
    Search,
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

/// Context menu submenus and the batch dialog (live in `PageState`: the context menu is the
/// Shell's, for the collection pages and the Library alike).
pub struct ListUi {
    pub menu_sub: Option<MenuSub>,
    /// Open batch input dialog and the entries it applies to.
    pub batch: Option<(BatchInput, Vec<AnimeId>)>,
    pub batch_field: Entity<InputState>,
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
        Self {
            menu_sub: None,
            batch: None,
            batch_field,
        }
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl AppState {
    /// Apply a batch edit to every entry in `ids` through the local-first edit path (each
    /// change goes into the offline update queue); re-reads the changed rows once.
    pub fn apply_batch(&mut self, ids: &[AnimeId], edit: &BatchEdit, cx: &mut Context<Self>) {
        let today = Self::today();
        let offset = chrono::Local::now().offset().local_minus_utc();
        let now = Self::now();
        let mut changed = 0;
        let mut error = None;
        let mut before = Vec::new();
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
                    self.drop_undo_of(id);
                    before.push((id, Some(row.entry.clone())));
                    changed += 1;
                }
                Err(err) => error = Some(err.to_string()),
            }
        }
        if changed > 0 {
            let ids: Vec<AnimeId> = before.iter().map(|(id, _)| *id).collect();
            self.reload_rows(&ids);
        }
        match error {
            Some(e) => self.flash(format!("Could not save: {e}"), true),
            None if changed > 0 => self.toast_batch(
                format!("Updated {}", plural(changed, "entry", "entries")),
                before,
            ),
            None => {}
        }
        cx.notify();
    }
}

impl Shell {
    /// MEDIA-03: remove the listed ones among `ids` (Del, the batch menu). Ten or fewer go at
    /// once with Undo; more ask first, listing the titles (UX.md 4.2).
    pub(crate) fn remove_entries(&mut self, ids: Vec<AnimeId>, cx: &mut Context<Self>) {
        let ids: Vec<AnimeId> = {
            let s = self.state.read(cx);
            ids.into_iter().filter(|id| s.row(*id).is_some()).collect()
        };
        if ids.len() > crate::shell::REMOVE_CONFIRM_ABOVE {
            self.confirm = Some(crate::shell::Confirm::Remove { ids });
            cx.notify();
        } else if !ids.is_empty() {
            self.state.update(cx, |s, cx| s.remove_many(&ids, cx));
        }
    }

    /// The selected entries among those shown, or the single selected entry of the page (#98).
    pub(crate) fn selected_ids(&self, cx: &Context<Self>) -> Vec<AnimeId> {
        let ids = match self.shown_collection(cx) {
            Some(page) => page.read(cx).collection_selected(cx),
            None => self.collection_selected(cx),
        };
        if ids.is_empty() {
            self.page_selected(cx).into_iter().collect()
        } else {
            ids
        }
    }

    /// MEDIA-07: copy the titles (or AniList links) of `ids`, one per line.
    pub(crate) fn copy_entries(&mut self, ids: &[AnimeId], links: bool, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let lines: Vec<String> = ids
            .iter()
            .filter_map(|&id| {
                let anime = self.find_anime(id, cx)?;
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
        let msg = if n == 1 {
            if links {
                "Copied link".to_string()
            } else {
                "Copied title".to_string()
            }
        } else {
            let what = if links {
                plural(n, "link", "links")
            } else {
                plural(n, "title", "titles")
            };
            format!("Copied {what}")
        };
        self.state.update(cx, |s, cx| {
            s.flash(msg, false);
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
        // A status for anime outside the list adds them (Search, Seasons).
        if let BatchEdit::Status(status) = &edit {
            let status = *status;
            let new: Vec<_> = ids
                .iter()
                .filter(|id| self.state.read(cx).row(**id).is_none())
                .filter_map(|id| self.find_anime(*id, cx))
                .collect();
            self.state.update(cx, |s, cx| {
                for a in &new {
                    s.add_to_list(a, status, cx);
                }
            });
        }
        self.state
            .update(cx, |s, cx| s.apply_batch(&ids, &edit, cx));
    }

    pub(crate) fn open_batch_input(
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
                        s.flash("Enter a whole number", true);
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

    /// Whether the context menu for `anime` acts on a multi-selection.
    fn batch_menu(&self, anime: AnimeId, cx: &Context<Self>) -> bool {
        let Some(c) = self.current_collection(cx) else {
            return false;
        };
        let check = |items: &Collections| {
            let sel = items.selection(c);
            sel.len() > 1 && sel.contains(anime)
        };
        match self.shown_collection(cx) {
            Some(page) => check(&page.read(cx).items),
            None => check(&self.pages.items),
        }
    }

    /// A row in the single-anime menu that opens `to`.
    pub(crate) fn menu_sub_row(
        theme: &Theme,
        key: &'static str,
        glyph: Icon,
        label: &'static str,
        to: MenuSub,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        menu_row(theme, false)
            .id(key)
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(layout::SPACE_SM_MD))
                    .child(icon(glyph).size(px(14.0)).text_color(theme.text_muted))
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
    }

    /// Link rows of the single-anime context menu: AniList, plus Search on in the anime page's
    /// More menu.
    pub(crate) fn menu_extra_rows(
        &self,
        theme: &Theme,
        id: AnimeId,
        known: bool,
        on_anime_page: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = vec![
            menu_row(theme, false)
                .id("menu-anilist")
                .child(
                    icon(Icon::ArrowRight)
                        .size(px(14.0))
                        .text_color(theme.text_muted),
                )
                .child("Open on AniList")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    cx.open_url(&id.anilist_url());
                    cx.notify();
                }))
                .into_any_element(),
        ];
        // "Search on" lives in the anime page's More menu only (#303).
        if on_anime_page && known {
            rows.push(
                Self::menu_sub_row(
                    theme,
                    "menu-search-on",
                    Icon::Search,
                    "Search on",
                    MenuSub::Search,
                    cx,
                )
                .into_any_element(),
            );
        }
        rows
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
        let any_listed = {
            let state = self.state.read(cx);
            ids.iter().any(|id| state.row(*id).is_some())
        };
        let (a, b, d, e) = (ids.clone(), ids.clone(), ids.clone(), ids);
        // #303: Edit and Remove only when something selected is on the list. Otherwise the
        // status list adds the anime, as "Add to list" does for a single one.
        let (key, glyph, label, sub) = if any_listed {
            ("batch-edit", Icon::Settings, "Edit", MenuSub::BatchEdit)
        } else {
            ("batch-add", Icon::Plus, "Add to list", MenuSub::BatchStatus)
        };
        let edit = vec![
            menu_row(theme, false)
                .id(key)
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(icon(glyph).size(px(14.0)).text_color(theme.text_muted))
                        .child(label),
                )
                .child(
                    icon(Icon::ChevronRight)
                        .size(px(14.0))
                        .text_color(theme.text_muted),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pages.list.menu_sub = Some(sub);
                    cx.notify();
                }))
                .into_any_element(),
        ];
        let copy = vec![
            Self::row(theme, "batch-copy-titles".into(), "Copy titles")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    this.copy_entries(&a, false, cx);
                }))
                .into_any_element(),
            Self::row(theme, "batch-copy-links".into(), "Copy links")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    this.copy_entries(&b, true, cx);
                }))
                .into_any_element(),
        ];
        let selection = vec![
            Self::row(theme, "batch-invert".into(), "Invert selection")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    this.invert_selection(cx);
                }))
                .into_any_element(),
            Self::row(theme, "batch-clear".into(), "Clear selection")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    this.clear_selection(cx);
                    this.set_shown_focus(d.first().copied(), cx);
                    cx.notify();
                }))
                .into_any_element(),
        ];
        // MEDIA-03: remove the whole selection.
        let mut remove: Vec<AnyElement> = Vec::new();
        if any_listed {
            remove.push(
                menu_row_danger(theme)
                    .id("batch-remove")
                    .child(icon(Icon::Trash).size(px(14.0)))
                    .child("Remove from list")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.remove_entries(e.clone(), cx);
                    }))
                    .into_any_element(),
            );
        }
        popover_card(theme)
            .w(px(220.0))
            .child(menu_heading(theme, &format!("{n} selected")))
            .children(join_sections(vec![edit, copy, selection, remove], || {
                menu_separator().into_any_element()
            }))
    }

    fn submenu(&self, theme: &Theme, sub: MenuSub, anime: AnimeId, cx: &mut Context<Self>) -> Div {
        let ids = if self.batch_menu(anime, cx) {
            self.selected_ids(cx)
        } else {
            vec![anime]
        };
        let rows: Vec<_> = {
            let state = self.state.read(cx);
            ids.iter()
                .filter_map(|&id| state.row(id).cloned())
                .collect()
        };
        // Without a listed anime the root menu has no Edit to go back to (#303).
        let parent = sub.parent().filter(|_| !rows.is_empty());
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
        let state = self.state.read(cx);
        match sub {
            MenuSub::Status => {
                let row = state.row(anime).cloned();
                let in_list = row.is_some();
                let current = row.as_ref().map(|r| r.entry.status.group());
                let found = self.shell_anime(anime, cx);
                card = card.child(menu_heading(
                    theme,
                    if in_list { "Status" } else { "Add to list" },
                ));
                let groups: &[ListGroup] = if in_list {
                    &ListGroup::ALL
                } else {
                    &[ListGroup::Watching, ListGroup::Planning]
                };
                for &group in groups {
                    let found = found.clone();
                    let is_current = current == Some(group);
                    card = card.child(
                        menu_row(theme, false)
                            .id(ElementId::from(SharedString::from(format!(
                                "menu-group-{}",
                                group.name()
                            ))))
                            .child(if is_current {
                                icon(Icon::Check)
                                    .size(px(14.0))
                                    .text_color(theme.accent)
                                    .into_any_element()
                            } else {
                                div().w(px(14.0)).flex_none().into_any_element()
                            })
                            .child(group.name())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.menu = None;
                                this.pages.list.menu_sub = None;
                                let status = group.status();
                                this.state.update(cx, |s, cx| {
                                    match (&found, s.row(anime).is_some()) {
                                        (_, true) => s.set_status(anime, status, cx),
                                        (Some(a), false) => s.add_to_list(a, status, cx),
                                        (None, false) => {}
                                    }
                                });
                            })),
                    );
                }
            }
            MenuSub::Score => {
                let current = state.row(anime).map(|r| r.entry.score);
                let list = menu_list("single-score-list").children(
                    state
                        .score_format()
                        .choices(current)
                        .into_iter()
                        .map(|(v, label, on)| {
                            menu_row(theme, false)
                                .id(ElementId::from(SharedString::from(format!(
                                    "menu-score-{v}"
                                ))))
                                .child(if on {
                                    icon(Icon::Check)
                                        .size(px(14.0))
                                        .text_color(theme.accent)
                                        .into_any_element()
                                } else {
                                    div().w(px(14.0)).flex_none().into_any_element()
                                })
                                .child(score_text(
                                    theme,
                                    if v == 0 {
                                        "No score".to_string()
                                    } else {
                                        label
                                    },
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.menu = None;
                                    this.pages.list.menu_sub = None;
                                    this.state.update(cx, |s, cx| s.set_score(anime, v, cx));
                                }))
                        }),
                );
                card = card.child(menu_heading(theme, "Score")).child(list);
            }
            MenuSub::Search => {
                card = card.child(menu_heading(theme, "Search on"));
                let found = state
                    .row(anime)
                    .map(|r| (r.anime.clone(), r.title.to_string()))
                    .or_else(|| {
                        self.find_anime(anime, cx)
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
                    Self::row(theme, key.into(), "Pick date\u{2026}").on_click(cx.listener(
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
                    .child(menu_heading(theme, "Started"))
                    .child(edit(
                        "batch-start-clear",
                        "Clear",
                        BatchEdit::ClearStarted,
                        ids.clone(),
                        cx,
                    ))
                    .child(edit(
                        "batch-start-airing",
                        "Air start",
                        BatchEdit::StartedFromAiring,
                        ids.clone(),
                        cx,
                    ))
                    .child(pick_date("batch-start-pick", false, &rows, cx))
                    .child(menu_heading(theme, "Completed"))
                    .child(edit(
                        "batch-done-clear",
                        "Clear",
                        BatchEdit::ClearCompleted,
                        ids.clone(),
                        cx,
                    ))
                    .child(edit(
                        "batch-done-airing",
                        "Air end",
                        BatchEdit::CompletedFromAiring,
                        ids.clone(),
                        cx,
                    ))
                    .child(edit(
                        "batch-done-updated",
                        "Last updated",
                        BatchEdit::CompletedFromLastUpdate,
                        ids.clone(),
                        cx,
                    ))
                    .child(pick_date("batch-done-pick", true, &rows, cx))
                    .child(menu_separator());
                for (key, label, kind) in [
                    ("batch-episode", "Progress\u{2026}", BatchInput::Episode),
                    ("batch-notes", "Notes\u{2026}", BatchInput::Notes),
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
                        if completed { "Completed" } else { "Started" },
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
                // Scroll long score scales inside the submenu (#348).
                let list = menu_list("batch-score-list").children(
                    state
                        .score_format()
                        .choices(common)
                        .into_iter()
                        .map(|(v, label, on)| {
                            let ids = ids.clone();
                            menu_row(theme, on)
                                .id(ElementId::from(SharedString::from(format!(
                                    "batch-score-{v}"
                                ))))
                                .child(div().w(px(14.0)))
                                .child(score_text(
                                    theme,
                                    if v == 0 {
                                        "No score".to_string()
                                    } else {
                                        label
                                    },
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.batch(ids.clone(), BatchEdit::Score(v), cx)
                                }))
                        }),
                );
                card = card.child(menu_heading(theme, "Score")).child(list);
            }
            MenuSub::BatchStatus => {
                let common = common_value(rows.iter().map(|r| r.entry.status.group()));
                let heading = if rows.is_empty() {
                    "Add to list"
                } else {
                    "Status"
                };
                card = card.child(menu_heading(theme, heading));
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
        let title = match kind {
            BatchInput::Episode => format!("Episodes watched ({})", ids.len()),
            BatchInput::Notes => format!("Notes ({})", ids.len()),
        };
        let card =
            dialog_card(&theme)
                .id("batch-card")
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.pages.list.batch = None;
                    cx.notify();
                }))
                .child(dialog_title(&theme, title))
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
