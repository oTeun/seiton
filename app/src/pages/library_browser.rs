//! Library page file browser (LIBR-08, MATCH-16): the tree of one library folder (or of every
//! folder) with Anime / Episode / Size columns, and an inspector for the selected entry: play,
//! the anime page, match by hand (#241) / lock / unmatch / ignore, rename (F2), move to the
//! recycle bin and show in the file manager. Executables are listed but never renamed or
//! deleted.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, AppContext as _, Context, Div, ElementId, Entity, InteractiveElement as _,
    IntoElement as _, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Point, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, anchored, deferred, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_core::AnimeId;
use seiton_library::LibraryIndex;
use seiton_library::files::{DirEntryInfo, is_executable, list_dir};
use seiton_store::{FileAction, LocalFileRow};
use seiton_ui::button::{btn_danger, btn_ghost, btn_primary};
use seiton_ui::frost::frosted;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::text_input;
use seiton_ui::menu::{menu_row, menu_separator, popover_card};
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, hairline, ink, layout, wash};
use seiton_ui::typography::ui_size;

use crate::nav::Page;
use crate::shell::Shell;

/// Most rows drawn at once (huge folders stay responsive).
const MAX_ROWS: usize = 1500;

/// Below this window width the inspector opens under the selected row instead of beside
/// the tree.
const SIDE_INSPECTOR_MIN_WIDTH: f32 = 1180.0;

/// The three views of the Library page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LibraryView {
    #[default]
    Anime,
    Files,
    Unrecognized,
}

/// The open dropdown of the Library page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryMenu {
    Scan,
    /// The menu of one folder card.
    Folder(usize),
}

/// What the right-click menu of a tree row offers, read when it opens.
#[derive(Clone, Debug)]
pub(crate) struct FileMenu {
    path: PathBuf,
    position: Point<Pixels>,
    anime: Option<AnimeId>,
    /// The main episode the file holds.
    episode: Option<u32>,
    /// Rename and delete are offered (not a library root, not a program).
    editable: bool,
    /// Ignored state when the file is in the index.
    ignored: Option<bool>,
    /// The match is locked (by hand or with Lock match).
    locked: bool,
}

#[derive(Default)]
pub struct LibraryBrowser {
    /// Library folder the views show (an index into the folders); `None` shows all of them.
    pub scope: Option<usize>,
    pub view: LibraryView,
    pub menu: Option<LibraryMenu>,
    expanded: HashSet<PathBuf>,
    listings: HashMap<PathBuf, Vec<DirEntryInfo>>,
    pub selected: Option<PathBuf>,
    pub(super) renaming: Option<(PathBuf, Entity<InputState>)>,
    confirm_delete: Option<PathBuf>,
    /// The right-click menu of a tree row (#104).
    pub(crate) file_menu: Option<FileMenu>,
    /// The open "Match to anime..." dialog (#241).
    pub(super) matching: Option<super::library_match::FileMatch>,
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
    /// A library folder itself (the top level of the "All folders" tree).
    root: bool,
}

/// "1.4 GB", "212 MB": file sizes for the tree and the inspector.
pub(super) fn human_size(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= 1024.0 * MB {
        format!("{:.1} GB", b / (1024.0 * MB))
    } else if b >= MB {
        format!("{:.0} MB", b / MB)
    } else {
        format!("{:.0} KB", (b / 1024.0).max(1.0))
    }
}

/// The parser's reading of a file name (MATCH-16 `parsed`): title, episode, group, folder.
pub(super) struct ParsedName {
    pub title: Option<String>,
    pub episode: Option<String>,
    pub group: Option<String>,
    pub folder: Option<String>,
}

impl ParsedName {
    pub fn of(row: &LocalFileRow) -> Self {
        let text = |key: &str| {
            row.parsed
                .get(key)
                .and_then(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .or_else(|| v.as_f64().map(|n| n.to_string()))
                })
                .filter(|s| !s.trim().is_empty())
        };
        Self {
            title: text("title"),
            episode: text("episode"),
            group: text("group"),
            folder: text("folder"),
        }
    }

    /// `Read as "Title" · episode 3 · SubsPlease`.
    pub fn summary(&self) -> String {
        let mut parts = vec![match &self.title {
            Some(t) => format!("Read as \u{201C}{t}\u{201D}"),
            None => "No title found in the name".to_string(),
        }];
        if let Some(e) = &self.episode {
            parts.push(format!("episode {e}"));
        }
        if let Some(g) = &self.group {
            parts.push(g.clone());
        }
        parts.join(" \u{B7} ")
    }
}

/// A ghost button with bright text (secondary actions).
pub(super) fn btn_outline(theme: &Theme, label: impl Into<SharedString>) -> Div {
    btn_ghost(theme, label).text_color(theme.text)
}

/// Uppercase group label inside the inspector.
fn group_label(theme: &Theme, label: &str) -> Div {
    div()
        .text_size(ui_size(layout::TEXT_TINY))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.text_faint)
        .child(SharedString::from(seiton_ui::menu::tracked_upper(label)))
}

impl Shell {
    /// F2: rename the selected file of the browser.
    pub(crate) fn rename_selected_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.state.read(cx).page(), Page::Library) {
            return;
        }
        if let Some(p) = self.pages.browser.selected.clone() {
            let roots = self.state.read(cx).settings.library.folders.clone();
            if !roots.contains(&p) {
                self.start_rename(p, window, cx);
            }
        }
    }

    pub(super) fn start_rename(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    pub(super) fn commit_rename(&mut self, cx: &mut Context<Self>) {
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

    /// The rename field with Save and Cancel, for a tree row or a Not recognized row.
    pub(super) fn rename_field(
        &mut self,
        theme: &Theme,
        key: impl Into<SharedString>,
        input: &Entity<InputState>,
        cx: &mut Context<Self>,
    ) -> Div {
        let key: SharedString = key.into();
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(div().flex_1().min_w_0().child(text_input(theme, input)))
            .child(
                btn_primary(theme, "Save")
                    .id(ElementId::from(SharedString::from(format!("{key}-save"))))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.commit_rename(cx);
                    })),
            )
            .child(
                btn_ghost(theme, "Cancel")
                    .id(ElementId::from(SharedString::from(format!("{key}-cancel"))))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.pages.browser.renaming = None;
                        cx.notify();
                    })),
            )
    }

    /// The rows of the tree: one folder's contents, or every folder as a top-level node.
    fn browser_rows(&mut self, folders: &[PathBuf]) -> Vec<TreeRow> {
        let mut out = Vec::new();
        match self.pages.browser.scope.filter(|i| *i < folders.len()) {
            Some(i) => {
                let root = folders[i].clone();
                self.walk_tree(&root, 0, &mut out);
            }
            None => {
                for f in folders {
                    if out.len() >= MAX_ROWS {
                        break;
                    }
                    let expanded = f.is_dir() && self.pages.browser.expanded.contains(f);
                    out.push(TreeRow {
                        entry: DirEntryInfo {
                            path: f.clone(),
                            name: f.display().to_string(),
                            is_dir: true,
                            size: 0,
                        },
                        depth: 0,
                        expanded,
                        root: true,
                    });
                    if expanded {
                        self.walk_tree(f, 1, &mut out);
                    }
                }
            }
        }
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
                root: false,
            });
            if expanded {
                self.walk_tree(&path, depth + 1, out);
            }
        }
    }

    /// The Files view: the tree, plus the inspector beside it on wide windows.
    pub(crate) fn library_files(
        &mut self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (folders, index, version) = {
            let s = self.state.read(cx);
            (
                s.settings.library.folders.clone(),
                s.library.clone(),
                s.data_version,
            )
        };
        if self.pages.browser.version != version {
            self.pages.browser.version = version;
            self.pages.browser.invalidate();
        }
        if let Some(i) = self.pages.browser.scope.filter(|i| *i < folders.len())
            && !folders[i].is_dir()
        {
            let kept = index.as_deref().map_or(0, |ix| {
                ix.rows()
                    .iter()
                    .filter(|r| r.shelved && Path::new(&r.root) == folders[i])
                    .count()
            });
            return super::library::not_connected_notice(theme, &folders[i], kept);
        }
        let wide = window.viewport_size().width >= px(SIDE_INSPECTOR_MIN_WIDTH);
        let rows = self.browser_rows(&folders);
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.0))
            .pl(px(12.0))
            .pr(px(14.0))
            .py(px(9.0))
            .bg(ink(0.02))
            .text_size(ui_size(layout::TEXT_TINY))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_faint)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(seiton_ui::menu::tracked_upper("Name")),
            )
            .child(
                div()
                    .w(px(210.0))
                    .flex_none()
                    .child(seiton_ui::menu::tracked_upper("Anime")),
            )
            .child(
                div()
                    .w(px(52.0))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .child(seiton_ui::menu::tracked_upper("Ep")),
            )
            .child(
                div()
                    .w(px(64.0))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .child(seiton_ui::menu::tracked_upper("Size")),
            );
        let mut list = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .overflow_hidden()
            .child(header);
        if rows.is_empty() {
            list = list.child(
                div()
                    .p(px(16.0))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child("This folder is empty."),
            );
        }
        let truncated = rows.len() >= MAX_ROWS;
        let mut inspector = None;
        for (i, r) in rows.into_iter().enumerate() {
            let selected = self.pages.browser.selected.as_deref() == Some(r.entry.path.as_path());
            if selected {
                let panel = self.browser_inspector(theme, &r.entry, r.root, index.as_deref(), cx);
                if wide {
                    inspector = Some(panel);
                    list = list.child(self.browser_row(theme, i, r, index.as_deref(), cx));
                } else {
                    list = list
                        .child(self.browser_row(theme, i, r, index.as_deref(), cx))
                        .child(div().px(px(12.0)).pb(px(12.0)).child(panel));
                }
            } else {
                list = list.child(self.browser_row(theme, i, r, index.as_deref(), cx));
            }
        }
        let mut tree = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(list);
        if truncated {
            tree = tree.child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child(format!(
                        "Showing the first {MAX_ROWS} entries; collapse folders to see more."
                    )),
            );
        }
        let mut out = div()
            .flex()
            .flex_row()
            .items_start()
            .gap(px(24.0))
            .child(tree);
        if let Some(menu) = self.pages.browser.file_menu.clone() {
            out = out.child(self.file_menu(theme, menu, cx));
        }
        if wide {
            out = out.child(
                div()
                    .w(px(300.0))
                    .flex_none()
                    .child(inspector.unwrap_or_else(|| {
                        div()
                        .rounded(px(layout::CARD_RADIUS))
                        .border_1()
                        .border_color(theme.border)
                        .p(px(20.0))
                        .text_size(ui_size(layout::TEXT_BODY))
                        .text_color(theme.text_muted)
                        .child(
                            "Select a file to see how it was matched and what you can do with it.",
                        )
                    })),
            );
        }
        out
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
        let is_dir = r.entry.is_dir;
        let exe = !is_dir && is_executable(&path);
        let offline = r.root && !path.is_dir();
        if let Some(id) = stored.as_ref().and_then(|s| s.media_id) {
            self.want_anime([id], cx);
        }
        let state = self.state.read(cx);
        // MATCH-16 states as text: the anime, "Ignored", "Not recognized" or "Program".
        let (anime_label, locked, episode_label, anime_id, dim) = match &stored {
            Some(row) if row.ignored => ("Ignored".to_string(), false, String::new(), None, true),
            Some(row) => match row.media_id {
                Some(id) => {
                    let title = state
                        .row(id)
                        .map(|r| r.title.to_string())
                        .or_else(|| state.anime(id).map(|a| state.title_of(a).to_string()))
                        .unwrap_or_else(|| format!("#{id}"));
                    let ep = match (row.kind.as_str(), row.episode) {
                        ("main", Some(e)) => e.to_string(),
                        ("special", Some(e)) => format!("S{e}"),
                        ("nc", _) => "OP/ED".into(),
                        _ => String::new(),
                    };
                    (title, row.locked, ep, Some(id), false)
                }
                None => (
                    "Not recognized".to_string(),
                    false,
                    String::new(),
                    None,
                    true,
                ),
            },
            None if exe => ("Program".to_string(), false, String::new(), None, true),
            None => (String::new(), false, String::new(), None, false),
        };
        let size = if is_dir {
            String::new()
        } else {
            human_size(r.entry.size)
        };
        let renaming = self
            .pages
            .browser
            .renaming
            .as_ref()
            .filter(|(p, _)| *p == path)
            .map(|(_, e)| e.clone());

        let glyph = if exe {
            Icon::Warning
        } else if is_dir {
            Icon::Folder
        } else if anime_id.is_some() {
            Icon::Play
        } else {
            Icon::List
        };
        let name_cell: AnyElement = match renaming {
            Some(input) => self
                .rename_field(theme, format!("lib-rename-{i}"), &input, cx)
                .into_any_element(),
            None => {
                let chevron = if r.expanded {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                };
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .pl(px(r.depth as f32 * 18.0))
                    .child(
                        div()
                            .w(px(11.0))
                            .flex_none()
                            .when(is_dir && !offline, |el| {
                                el.child(icon(chevron).size(px(11.0)).text_color(theme.text_faint))
                            }),
                    )
                    .child(
                        icon(if offline { Icon::Offline } else { glyph })
                            .size(px(13.0))
                            .text_color(if exe { theme.warning } else { theme.text_faint }),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(if dim { theme.text_muted } else { theme.text })
                            .when(is_dir, |el| el.font_weight(gpui::FontWeight::MEDIUM))
                            .child(r.entry.name.clone()),
                    )
                    .when(offline, |el| {
                        el.child(seiton_ui::badge::badge(theme, "Not connected"))
                    })
                    .into_any_element()
            }
        };

        let toggle_path = path.clone();
        let menu = FileMenu {
            path: path.clone(),
            position: Point::default(),
            anime: anime_id,
            episode: stored
                .as_ref()
                .filter(|row| row.kind == "main")
                .and_then(|row| row.episode),
            editable: !is_dir || !r.root,
            ignored: stored.as_ref().map(|row| row.ignored),
            locked,
        };
        let menu = FileMenu {
            editable: menu.editable && !exe && !r.root,
            ..menu
        };
        let el = div()
            .id(("lib-row", i))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.0))
            .pl(px(12.0))
            .pr(px(14.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(hairline(0.05))
            .text_size(ui_size(layout::TEXT_BODY))
            .cursor_pointer()
            .when(selected, |el| el.bg(theme.selected_bg()))
            .when(!selected, |el| el.hover(|s| s.bg(wash(0.04))))
            .child(name_cell)
            .child(
                div()
                    .w(px(210.0))
                    .flex_none()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(if dim {
                        theme.text_faint
                    } else {
                        theme.text_muted
                    })
                    .child(
                        div()
                            .truncate()
                            .when(dim, |el| el.italic())
                            .child(anime_label),
                    )
                    .when(locked, |el| {
                        el.child(seiton_ui::badge::badge(theme, "Locked"))
                    }),
            )
            .child(
                div()
                    .w(px(52.0))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(episode_label),
            )
            .child(
                div()
                    .w(px(64.0))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child(size),
            )
            // A click selects (and folds a folder); double clicks mean nothing (#104): the
            // inspector and the right-click menu hold the actions.
            .on_click(cx.listener(move |this, _, _, cx| {
                let b = &mut this.pages.browser;
                if is_dir && !offline && !b.expanded.remove(&toggle_path) {
                    b.expanded.insert(toggle_path.clone());
                }
                if this.pages.browser.selected.as_ref() != Some(&toggle_path) {
                    this.pages.browser.confirm_delete = None;
                }
                this.pages.browser.selected = Some(toggle_path.clone());
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    let b = &mut this.pages.browser;
                    if b.selected.as_ref() != Some(&menu.path) {
                        b.confirm_delete = None;
                    }
                    b.selected = Some(menu.path.clone());
                    b.file_menu = Some(FileMenu {
                        position: ev.position,
                        ..menu.clone()
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        el.into_any_element()
    }

    /// The right-click menu of a tree row (#104): the inspector's actions at the pointer.
    fn file_menu(&self, theme: &Theme, menu: FileMenu, cx: &mut Context<Self>) -> AnyElement {
        let item = |key: &'static str, glyph: Icon, label: String| {
            menu_row(theme, false)
                .id(key)
                .child(icon(glyph).size(px(14.0)).text_color(theme.text_muted))
                .child(label)
        };
        let close = |this: &mut Shell| this.pages.browser.file_menu = None;
        let mut card = popover_card(theme).w(px(220.0));
        if let Some(id) = menu.anime {
            if let Some(ep) = menu.episode {
                card = card.child(
                    item("lib-menu-play", Icon::Play, format!("Play episode {ep}")).on_click(
                        cx.listener(move |this, _, _, cx| {
                            close(this);
                            this.state.update(cx, |s, cx| s.play_episode(id, ep, cx));
                        }),
                    ),
                );
            }
            card = card
                .child(
                    item("lib-menu-anime", Icon::Info, "Open anime page".into()).on_click(
                        cx.listener(move |this, _, _, cx| {
                            close(this);
                            this.open_details(id, cx);
                        }),
                    ),
                )
                .child(menu_separator());
        }
        if menu.editable {
            let p = menu.path.clone();
            card = card.child(
                item("lib-menu-rename", Icon::List, "Rename (F2)".into()).on_click(cx.listener(
                    move |this, _, window, cx| {
                        close(this);
                        this.start_rename(p.clone(), window, cx);
                    },
                )),
            );
        }
        let p = menu.path.clone();
        card = card.child(
            item("lib-menu-reveal", Icon::Folder, "Show in folder".into()).on_click(cx.listener(
                move |this, _, _, cx| {
                    close(this);
                    if let Err(e) = seiton_platform::shell::open_path(&p) {
                        this.state.update(cx, |s, _| {
                            s.flash(format!("Could not open the folder: {e}"), true);
                        });
                    }
                    cx.notify();
                },
            )),
        );
        // #241: match by hand, and give a locked file back to the matcher.
        if menu.ignored == Some(false) {
            let p = menu.path.clone();
            card = card.child(menu_separator()).child(
                item("lib-menu-match", Icon::Link, "Match to anime...".into()).on_click(
                    cx.listener(move |this, _, window, cx| {
                        close(this);
                        this.open_match_dialog(p.clone(), window, cx);
                    }),
                ),
            );
        }
        if menu.locked {
            let p = menu.path.clone();
            card = card.child(
                item("lib-menu-unmatch", Icon::Sync, "Unmatch".into()).on_click(cx.listener(
                    move |this, _, _, cx| {
                        close(this);
                        this.state
                            .update(cx, |s, cx| s.file_action(&p, FileAction::Unmatch, cx));
                    },
                )),
            );
        }
        if let Some(ignored) = menu.ignored {
            let (action, label, glyph) = if ignored {
                (FileAction::Unignore, "Unignore", Icon::Check)
            } else {
                (FileAction::Ignore, "Ignore", Icon::Close)
            };
            let p = menu.path.clone();
            card = card.child(
                item("lib-menu-ignore", glyph, label.into()).on_click(cx.listener(
                    move |this, _, _, cx| {
                        close(this);
                        this.state.update(cx, |s, cx| s.file_action(&p, action, cx));
                    },
                )),
            );
        }
        if menu.editable {
            let p = menu.path.clone();
            card = card.child(menu_separator()).child(
                item("lib-menu-delete", Icon::Trash, "Delete...".into())
                    .text_color(theme.danger)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this);
                        // The inspector asks before anything moves to the recycle bin.
                        this.pages.browser.confirm_delete = Some(p.clone());
                        this.pages.browser.renaming = None;
                        cx.notify();
                    })),
            );
        }
        deferred(
            anchored()
                .position(menu.position)
                .snap_to_window_with_margin(px(8.0))
                .child(
                    div()
                        .id("library-file-menu")
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.pages.browser.file_menu = None;
                            cx.notify();
                        }))
                        .child(frosted(layout::CARD_RADIUS, card)),
                ),
        )
        .priority(1)
        .into_any_element()
    }

    /// The inspector for the selected entry: what it is, how it was matched, and its actions.
    fn browser_inspector(
        &mut self,
        theme: &Theme,
        entry: &DirEntryInfo,
        root: bool,
        index: Option<&LibraryIndex>,
        cx: &mut Context<Self>,
    ) -> Div {
        let path = entry.path.clone();
        let is_dir = entry.is_dir;
        let exe = !is_dir && is_executable(&path);
        let stored = index.and_then(|ix| ix.row(&path)).cloned();
        let confirm = self.pages.browser.confirm_delete.as_deref() == Some(path.as_path());
        let where_ = path
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default();

        let mut panel = div()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .p(px(20.0))
            .rounded(px(layout::CARD_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_BODY))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(if root {
                                path.display().to_string()
                            } else {
                                entry.name.clone()
                            }),
                    )
                    .when(!root, |el| {
                        el.child(
                            div()
                                .text_size(ui_size(layout::TEXT_SMALL))
                                .text_color(theme.text_faint)
                                .child(where_),
                        )
                    }),
            );

        let button = |label: &'static str, key: &'static str| btn_outline(theme, label).id(key);

        if let Some(row) = stored.as_ref().filter(|_| !is_dir) {
            let parsed = ParsedName::of(row);
            // Match: the anime with its poster, or why there is none.
            match row.media_id.filter(|_| !row.ignored) {
                Some(id) => {
                    self.want_anime([id], cx);
                    let anime = self.state.read(cx).anime(id).cloned();
                    let source = anime.as_ref().and_then(|a| self.poster_of(a, cx));
                    let state = self.state.read(cx);
                    let title = state
                        .row(id)
                        .map(|r| r.title.to_string())
                        .or_else(|| anime.as_ref().map(|a| state.title_of(a).to_string()))
                        .unwrap_or_else(|| format!("#{id}"));
                    let what = match (row.kind.as_str(), row.episode) {
                        ("main", Some(e)) => format!("Episode {e}"),
                        ("special", Some(e)) => format!("Special {e}"),
                        ("nc", _) => "Opening / ending".to_string(),
                        _ => "Extra".to_string(),
                    };
                    let what = if row.locked {
                        format!("{what} \u{B7} match locked")
                    } else {
                        what
                    };
                    panel = panel.child(
                        div()
                            .id("lib-insp-anime")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .p(px(8.0))
                            .rounded(px(layout::CONTROL_RADIUS))
                            .bg(ink(0.04))
                            .cursor_pointer()
                            .hover(|s| s.bg(wash(0.07)))
                            .child(poster(
                                theme,
                                ("lib-insp-poster", id.0 as usize),
                                source,
                                34.0,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(ui_size(layout::TEXT_BODY))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_size(ui_size(layout::TEXT_SMALL))
                                            .text_color(theme.text_faint)
                                            .child(what),
                                    ),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| this.open_details(id, cx))),
                    );
                    if let ("main", Some(ep)) = (row.kind.as_str(), row.episode) {
                        panel = panel.child(
                            btn_primary(theme, format!("Play episode {ep}"))
                                .id("lib-play")
                                .w_full()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state.update(cx, |s, cx| s.play_episode(id, ep, cx));
                                })),
                        );
                    }
                }
                None => {
                    let hint = if row.ignored {
                        "Ignored. Scans skip this file and it is never matched."
                    } else {
                        "Not recognized. Match it to an anime by hand, or rename the file or add \
                         a matching rule and scan again."
                    };
                    panel = panel.child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .p(px(10.0))
                            .rounded(px(layout::CONTROL_RADIUS))
                            .bg(ink(0.04))
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_muted)
                            .child(icon(Icon::Info).size(px(14.0)).text_color(theme.text_faint))
                            .child(div().flex_1().min_w_0().child(hint)),
                    );
                }
            }
            // What the parser read from the name.
            let mut facts: Vec<(&'static str, String)> = Vec::new();
            if let Some(t) = parsed.title.clone() {
                facts.push(("Read as", t));
            }
            if let Some(e) = parsed.episode.clone() {
                facts.push(("Episode", e));
            }
            if let Some(g) = parsed.group.clone() {
                facts.push(("Group", g));
            }
            if let Some(f) = parsed.folder.clone() {
                facts.push(("Folder", f));
            }
            facts.push(("Size", human_size(entry.size)));
            panel = panel.child(fact_list(theme, facts));

            // Match actions (MATCH-16): by hand (#241), lock, unmatch, ignore.
            let match_by_hand = (!row.ignored).then(|| {
                let p = path.clone();
                button("Match to anime...", "lib-match").on_click(cx.listener(
                    move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_match_dialog(p.clone(), window, cx);
                    },
                ))
            });
            let p = path.clone();
            let action = |a: FileAction, label: &'static str, key: &'static str| {
                let p = p.clone();
                button(label, key).on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.state.update(cx, |s, cx| s.file_action(&p, a, cx));
                }))
            };
            let mut actions = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(6.0))
                .children(match_by_hand);
            if row.media_id.is_some() && !row.ignored {
                actions = actions.child(if row.locked {
                    action(FileAction::Unlock, "Unlock", "lib-unlock")
                } else {
                    action(FileAction::Lock, "Lock match", "lib-lock")
                });
                actions = actions.child(action(FileAction::Unmatch, "Unmatch", "lib-unmatch"));
            }
            actions = actions.child(if row.ignored {
                action(FileAction::Unignore, "Unignore", "lib-unignore")
            } else {
                action(FileAction::Ignore, "Ignore", "lib-ignore")
            });
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(group_label(theme, "Match"))
                    .child(actions),
            );
        } else if !is_dir {
            panel = panel.child(fact_list(theme, vec![("Size", human_size(entry.size))]));
        }

        // File actions.
        let op = path.clone();
        let reveal =
            button("Show in folder", "lib-reveal").on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if let Err(e) = seiton_platform::shell::open_path(&op) {
                    this.state.update(cx, |s, cx| {
                        s.flash(format!("Could not open the folder: {e}"), true);
                        cx.notify();
                    });
                }
            }));
        let mut file = div().flex().flex_row().flex_wrap().gap(px(6.0));
        let mut hint = None;
        if root {
            file = file.child(reveal);
            hint = Some("Remove the folder from the library in its card's menu.");
        } else if exe {
            file = file.child(reveal);
            hint = Some("Programs are listed but never renamed or deleted here.");
        } else {
            let (rp, dp) = (path.clone(), path.clone());
            file = file
                .child(button("Rename (F2)", "lib-rename").on_click(cx.listener(
                    move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.start_rename(rp.clone(), window, cx);
                    },
                )))
                .child(reveal)
                .child(
                    btn_ghost(
                        theme,
                        if is_dir {
                            "Delete folder..."
                        } else {
                            "Delete..."
                        },
                    )
                    .text_color(theme.danger)
                    .id("lib-delete")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.pages.browser.confirm_delete = Some(dp.clone());
                        this.pages.browser.renaming = None;
                        cx.notify();
                    })),
                );
        }
        let mut file_group = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(group_label(theme, if is_dir { "Folder" } else { "File" }))
            .child(file);
        if let Some(h) = hint {
            file_group = file_group.child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child(h),
            );
        }
        if confirm {
            let p = path.clone();
            file_group = file_group.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .p(px(10.0))
                    .rounded(px(layout::CONTROL_RADIUS))
                    .bg(theme.danger.opacity(0.10))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .child(if is_dir {
                        "Move this folder and everything in it to the recycle bin?"
                    } else {
                        "Move this file to the recycle bin?"
                    })
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .gap(px(6.0))
                            .child(
                                btn_danger(theme, "Move to recycle bin")
                                    .id("lib-trash-ok")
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
                            .child(btn_ghost(theme, "Cancel").id("lib-trash-cancel").on_click(
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.pages.browser.confirm_delete = None;
                                    cx.notify();
                                }),
                            )),
                    ),
            );
        }
        panel.child(file_group)
    }
}

/// Label / value pairs in two columns.
fn fact_list(theme: &Theme, facts: Vec<(&'static str, String)>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .text_size(ui_size(layout::TEXT_SMALL))
        .children(facts.into_iter().map(|(k, v)| {
            div()
                .flex()
                .flex_row()
                .gap(px(10.0))
                .child(
                    div()
                        .w(px(80.0))
                        .flex_none()
                        .text_color(theme.text_faint)
                        .child(k),
                )
                .child(div().flex_1().min_w_0().text_color(theme.text).child(v))
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_like_a_file_manager() {
        assert_eq!(human_size(1_503_238_553), "1.4 GB");
        assert_eq!(human_size(222_298_112), "212 MB");
        assert_eq!(human_size(10), "1 KB");
    }

    #[test]
    fn parsed_name_summary() {
        let p = ParsedName {
            title: Some("Dandadan".into()),
            episode: Some("3".into()),
            group: Some("SubsPlease".into()),
            folder: None,
        };
        assert_eq!(
            p.summary(),
            "Read as \u{201C}Dandadan\u{201D} \u{B7} episode 3 \u{B7} SubsPlease"
        );
        let none = ParsedName {
            title: None,
            episode: None,
            group: None,
            folder: None,
        };
        assert_eq!(none.summary(), "No title found in the name");
    }
}
