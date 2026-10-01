//! Library page file browser (LIBR-08, MATCH-16): pick a library folder, browse its tree
//! with Anime / Episode columns, and act on a file: play, details, lock / ignore / unmatch,
//! rename (F2), move to the recycle bin, show in the file manager. Executables are listed but
//! never renamed or deleted.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, AppContext as _, Context, Div, ElementId, Entity, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_library::LibraryIndex;
use seiton_library::files::{DirEntryInfo, is_executable, list_dir};
use seiton_store::FileAction;
use seiton_ui::button::{btn_danger, btn_ghost, btn_primary};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::text_input;
use seiton_ui::theme::{Theme, hairline, layout, wash};
use seiton_ui::typography::ui_size;

use super::section_title;
use crate::nav::Page;
use crate::shell::Shell;

/// Most rows drawn at once (huge folders stay responsive).
const MAX_ROWS: usize = 1500;

#[derive(Default)]
pub struct LibraryBrowser {
    /// Index into the library folders.
    pub location: usize,
    expanded: HashSet<PathBuf>,
    listings: HashMap<PathBuf, Vec<DirEntryInfo>>,
    pub selected: Option<PathBuf>,
    renaming: Option<(PathBuf, Entity<InputState>)>,
    confirm_delete: Option<PathBuf>,
    /// `AppState::data_version` the listings were read at.
    version: u64,
}

impl LibraryBrowser {
    fn listing(&mut self, dir: &Path) -> &[DirEntryInfo] {
        self.listings
            .entry(dir.to_path_buf())
            .or_insert_with(|| list_dir(dir))
    }

    fn invalidate(&mut self) {
        self.listings.clear();
    }
}

/// One visible row of the tree.
struct TreeRow {
    entry: DirEntryInfo,
    depth: usize,
    expanded: bool,
}

impl Shell {
    /// F2: rename the selected file of the browser.
    pub(crate) fn rename_selected_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.state.read(cx).page(), Page::Library) {
            return;
        }
        if let Some(p) = self.pages.browser.selected.clone() {
            self.start_rename(p, window, cx);
        }
    }

    fn start_rename(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if is_executable(&path) {
            self.state.update(cx, |s, cx| {
                s.flash("Programs cannot be renamed here.", true);
                cx.notify();
            });
            return;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |i, cx| {
            i.set_value(name, window, cx);
            i.focus(window, cx);
        });
        cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.commit_rename(cx);
            }
        })
        .detach();
        self.pages.browser.renaming = Some((path, input));
        self.pages.browser.confirm_delete = None;
        cx.notify();
    }

    fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some((path, input)) = self.pages.browser.renaming.take() else {
            return;
        };
        let name = input.read(cx).value().trim().to_string();
        let current = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name != current {
            let renamed = self
                .state
                .update(cx, |s, cx| s.rename_file(&path, &name, cx));
            match renamed {
                Some(to) => {
                    self.pages.browser.selected = Some(to);
                    self.pages.browser.invalidate();
                }
                None => self.pages.browser.renaming = Some((path, input)),
            }
        }
        cx.notify();
    }

    fn browser_rows(&mut self, root: &Path) -> Vec<TreeRow> {
        let mut out = Vec::new();
        self.walk_tree(root, 0, &mut out);
        out
    }

    /// Depth-first over expanded folders, in listing order.
    fn walk_tree(&mut self, dir: &Path, depth: usize, out: &mut Vec<TreeRow>) {
        let entries = self.pages.browser.listing(dir).to_vec();
        for e in entries {
            if out.len() >= MAX_ROWS {
                return;
            }
            let expanded = e.is_dir && self.pages.browser.expanded.contains(&e.path);
            let path = e.path.clone();
            out.push(TreeRow {
                entry: e,
                depth,
                expanded,
            });
            if expanded {
                self.walk_tree(&path, depth + 1, out);
            }
        }
    }

    pub(crate) fn library_browser(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let (folders, index, version) = {
            let s = self.state.read(cx);
            (
                s.settings.library.folders.clone(),
                s.library.clone(),
                s.data_version,
            )
        };
        if folders.is_empty() {
            return div();
        }
        if self.pages.browser.version != version {
            self.pages.browser.version = version;
            self.pages.browser.invalidate();
        }
        let loc = self.pages.browser.location.min(folders.len() - 1);
        let root = folders[loc].clone();

        // The folder picker uses the same segmented tabs as the list view switcher.
        let mut chips = seiton_ui::tabs::tab_bar().flex_wrap();
        for (i, f) in folders.iter().enumerate() {
            let label = f.display().to_string();
            let chip = seiton_ui::tabs::tab(theme, label, i == loc);
            chips = chips.child(
                chip.id(ElementId::from(SharedString::from(format!("lib-loc-{i}"))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pages.browser.location = i;
                        this.pages.browser.selected = None;
                        cx.notify();
                    })),
            );
        }

        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(section_title(theme, "Files"))
            .child(chips);
        if !root.is_dir() {
            return body.child(seiton_ui::badge::notice_chip(
                theme,
                true,
                "This folder is not available right now; its files are kept until it returns.",
            ));
        }
        let rows = self.browser_rows(&root);
        let header = div()
            .flex()
            .flex_row()
            .gap(px(12.0))
            .px(px(8.0))
            .py(px(4.0))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_faint)
            .child(div().flex_1().min_w_0().child("Name"))
            .child(div().w(px(220.0)).flex_none().child("Anime"))
            .child(div().w(px(70.0)).flex_none().child("Episode"));
        let mut list = div()
            .flex()
            .flex_col()
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .child(header);
        if rows.is_empty() {
            list = list.child(
                div()
                    .p(px(12.0))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child("This folder is empty."),
            );
        }
        let truncated = rows.len() >= MAX_ROWS;
        for (i, r) in rows.into_iter().enumerate() {
            list = list.child(self.browser_row(theme, i, r, index.as_deref(), cx));
        }
        body = body.child(list);
        if truncated {
            body = body.child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(format!(
                        "Showing the first {MAX_ROWS} entries; collapse folders to see more."
                    )),
            );
        }
        body
    }

    fn browser_row(
        &mut self,
        theme: &Theme,
        i: usize,
        r: TreeRow,
        index: Option<&LibraryIndex>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = r.entry.path.clone();
        let selected = self.pages.browser.selected.as_deref() == Some(path.as_path());
        let stored = index.and_then(|ix| ix.row(&path)).cloned();
        let state = self.state.read(cx);
        let (anime_label, episode_label, anime_id) = match &stored {
            Some(row) if row.ignored => ("Ignored".to_string(), String::new(), None),
            Some(row) => match row.media_id {
                Some(id) => {
                    let title = state
                        .row(id)
                        .map(|r| r.title.to_string())
                        .or_else(|| {
                            state
                                .services
                                .store
                                .get_anime(id)
                                .ok()
                                .flatten()
                                .map(|a| state.title_of(&a).to_string())
                        })
                        .unwrap_or_else(|| format!("#{id}"));
                    let ep = match (row.kind.as_str(), row.episode) {
                        ("main", Some(e)) => e.to_string(),
                        ("special", Some(e)) => format!("S{e}"),
                        ("nc", _) => "OP/ED".into(),
                        _ => String::new(),
                    };
                    let title = if row.locked {
                        format!("{title} (locked)")
                    } else {
                        title
                    };
                    (title, ep, Some(id))
                }
                None => ("Not recognized".to_string(), String::new(), None),
            },
            None => (String::new(), String::new(), None),
        };
        let renaming = self
            .pages
            .browser
            .renaming
            .as_ref()
            .filter(|(p, _)| *p == path)
            .map(|(_, e)| e.clone());
        let confirm = self.pages.browser.confirm_delete.as_deref() == Some(path.as_path());
        let is_dir = r.entry.is_dir;
        let exe = !is_dir && is_executable(&path);

        let glyph = if is_dir {
            if r.expanded {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            }
        } else if exe {
            Icon::Warning
        } else if anime_id.is_some() {
            Icon::Play
        } else {
            Icon::List
        };
        let name_cell: AnyElement = match renaming {
            Some(input) => div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .gap(px(6.0))
                .child(div().flex_1().child(text_input(theme, &input)))
                .child(
                    btn_primary(theme, "Save")
                        .id(("lib-rename-save", i))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.commit_rename(cx);
                        })),
                )
                .child(
                    btn_ghost(theme, "Cancel")
                        .id(("lib-rename-cancel", i))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.pages.browser.renaming = None;
                            cx.notify();
                        })),
                )
                .into_any_element(),
            None => div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .pl(px(r.depth as f32 * 16.0))
                .child(icon(glyph).size(px(13.0)).text_color(if exe {
                    theme.warning
                } else {
                    theme.text_muted
                }))
                .child(div().truncate().child(r.entry.name.clone()))
                .into_any_element(),
        };

        let toggle_path = path.clone();
        let mut el = div()
            .id(("lib-row", i))
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(hairline(0.05))
            .when(selected, |el| el.bg(theme.selected_bg()))
            .when(!selected, |el| el.hover(|s| s.bg(wash(0.04))))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(8.0))
                    .py(px(5.0))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .child(name_cell)
                    .child(
                        div()
                            .w(px(220.0))
                            .flex_none()
                            .truncate()
                            .text_color(theme.text_muted)
                            .child(anime_label),
                    )
                    .child(
                        div()
                            .w(px(70.0))
                            .flex_none()
                            .truncate()
                            .text_color(theme.text_muted)
                            .child(episode_label),
                    ),
            )
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                let b = &mut this.pages.browser;
                if is_dir {
                    if !b.expanded.remove(&toggle_path) {
                        b.expanded.insert(toggle_path.clone());
                    }
                } else if ev.click_count() >= 2
                    && let Some(id) = anime_id
                {
                    this.open_details(id, cx);
                }
                this.pages.browser.selected = Some(toggle_path.clone());
                cx.notify();
            }));

        if selected && !exe {
            el = el.child(self.browser_actions(theme, i, &path, is_dir, &stored, confirm, cx));
        }
        el.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn browser_actions(
        &mut self,
        theme: &Theme,
        i: usize,
        path: &Path,
        is_dir: bool,
        stored: &Option<seiton_store::LocalFileRow>,
        confirm: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut bar = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(6.0))
            .px(px(8.0))
            .pb(px(6.0));
        if confirm {
            let p = path.to_path_buf();
            return bar
                .child(
                    div()
                        .text_color(theme.warning)
                        .child("Move this to the recycle bin?"),
                )
                .child(
                    btn_danger(theme, "Move to recycle bin")
                        .id(("lib-trash-ok", i))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.pages.browser.confirm_delete = None;
                            if this.state.update(cx, |s, cx| s.trash_file(&p, cx)) {
                                this.pages.browser.selected = None;
                                this.pages.browser.invalidate();
                            }
                            cx.notify();
                        })),
                )
                .child(
                    btn_ghost(theme, "Cancel")
                        .id(("lib-trash-cancel", i))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.pages.browser.confirm_delete = None;
                            cx.notify();
                        })),
                );
        }
        let button = |label: &'static str, key: &'static str| btn_ghost(theme, label).id((key, i));
        if let Some(row) = stored {
            let p = path.to_path_buf();
            if let (Some(id), "main", Some(ep)) = (row.media_id, row.kind.as_str(), row.episode) {
                bar = bar
                    .child(button("Play", "lib-play").on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.state.update(cx, |s, cx| s.play_episode(id, ep, cx));
                        },
                    )))
                    .child(button("Details", "lib-details").on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_details(id, cx);
                        },
                    )));
            }
            let action = |a: FileAction, label: &'static str, key: &'static str| {
                let p = p.clone();
                button(label, key).on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.state.update(cx, |s, cx| s.file_action(&p, a, cx));
                }))
            };
            if row.media_id.is_some() {
                bar = bar.child(if row.locked {
                    action(FileAction::Unlock, "Unlock", "lib-unlock")
                } else {
                    action(FileAction::Lock, "Lock match", "lib-lock")
                });
                bar = bar.child(action(FileAction::Unmatch, "Unmatch", "lib-unmatch"));
            }
            bar = bar.child(if row.ignored {
                action(FileAction::Unignore, "Unignore", "lib-unignore")
            } else {
                action(FileAction::Ignore, "Ignore", "lib-ignore")
            });
        }
        let (rp, dp, op) = (path.to_path_buf(), path.to_path_buf(), path.to_path_buf());
        bar.child(button("Rename (F2)", "lib-rename").on_click(cx.listener(
            move |this, _, window, cx| {
                cx.stop_propagation();
                this.start_rename(rp.clone(), window, cx);
            },
        )))
        .child(
            button(
                if is_dir {
                    "Delete folder..."
                } else {
                    "Delete..."
                },
                "lib-delete",
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.pages.browser.confirm_delete = Some(dp.clone());
                this.pages.browser.renaming = None;
                cx.notify();
            })),
        )
        .child(button("Show in folder", "lib-reveal").on_click(cx.listener(
            move |this, _, _, cx| {
                cx.stop_propagation();
                if let Err(e) = seiton_platform::shell::open_path(&op) {
                    this.state.update(cx, |s, cx| {
                        s.flash(format!("Could not open the folder: {e}"), true);
                        cx.notify();
                    });
                }
            },
        )))
    }
}
