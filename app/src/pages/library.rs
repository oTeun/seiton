//! Library page (LIBR-01/05/08, MATCH-16): the library folders as cards that also pick the
//! scope, the scan state, and three views of what the episode index recognized: Anime, Files
//! (the file browser, see `library_browser`) and Not recognized.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Weak};

use gpui::{
    AnyElement, Context, Div, ElementId, ExternalPaths, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use seiton_core::format::format_episode_range;
use seiton_core::{AnimeId, ListGroup};
use seiton_library::{FolderStats, LibraryIndex};
use seiton_store::{FileAction, LocalFileRow};
use seiton_ui::anime::{AnimeRowModel, ROW_H, RowSlots, anime_row};
use seiton_ui::button::{btn_ghost, btn_primary, icon_button};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{float, menu_row, menu_separator, popover_card};
use seiton_ui::page::page_header;
use seiton_ui::tabs::{underline_bar, underline_tab};
use seiton_ui::theme::{Theme, hairline, ink, layout, wash};
use seiton_ui::typography::ui_size;
use seiton_ui::windowed::windowed_rows;

use super::anime_item::{Collection, ItemHost as _, ItemScope};
use super::cards::CardHost as _;
use super::library_browser::{LibraryMenu, LibraryView, ParsedName, btn_outline};
use super::list_library::is_playing;
use super::settings::SettingsPage;
use crate::posters::poster_for_url;
use crate::shell::Shell;
use crate::state::AppState;

/// Side padding of the Library page (wider than the shared page frame).
const GUTTER: f32 = layout::PAGE_GUTTER;
/// Longest series that still gets an episode strip; longer ones show the range only.
const MAX_STRIP: u32 = 60;
/// Most Not recognized rows drawn at once.
const MAX_UNRECOGNIZED: usize = 200;

/// The counts of the page head, the folder cards and the tabs, kept until the index or the
/// folders change (#258).
pub(super) struct LibraryStats {
    /// The index counted. `Weak`, so that an old index is freed while another page shows.
    index: Weak<LibraryIndex>,
    folders: Vec<PathBuf>,
    /// By folder, in the order of `folders`.
    by_folder: Vec<FolderStats>,
    anime: usize,
    /// Files on drives that are not connected.
    kept: usize,
}

impl LibraryStats {
    /// Files of folder `i` that are kept while its drive is not connected.
    pub(super) fn kept_in(&self, i: usize) -> usize {
        self.by_folder[i].kept
    }
}

/// The order of the Anime view, kept until the index, the scope or a title changes (#258).
/// Progress, status and episodes are read when a row is drawn.
pub(super) struct AnimeLines {
    index: Weak<LibraryIndex>,
    folder: Option<PathBuf>,
    titles_version: u64,
    ids: Vec<AnimeId>,
}

/// Whether `kept` points at `index` itself. A `Weak` keeps the address taken, so a new index
/// never looks like the old one.
fn same_index(kept: &Weak<LibraryIndex>, index: &Arc<LibraryIndex>) -> bool {
    std::ptr::eq(kept.as_ptr(), Arc::as_ptr(index))
}

/// The display title of `id`, on the list or not.
pub(super) fn title_for(state: &AppState, id: AnimeId) -> SharedString {
    state
        .row(id)
        .map(|r| r.title.clone())
        .or_else(|| state.anime(id).map(|a| state.title_of(a)))
        .unwrap_or_else(|| format!("#{id}").into())
}

/// "1,446" for the counts in the page head.
fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// "Episodes 1-12 · 12 of 24" for a row of the Anime view.
fn episode_summary(eps: &[u32], total: Option<u32>) -> String {
    let contiguous = match (eps.first(), eps.last()) {
        (Some(a), Some(b)) if eps.len() as u32 == b - a + 1 => Some(if a == b {
            format!("Episode {a}")
        } else {
            format!("Episodes {}", format_episode_range(*a, *b))
        }),
        _ => None,
    };
    match (contiguous, total) {
        (Some(range), Some(t)) if t > 1 => format!("{range} \u{B7} {} of {t}", eps.len()),
        (Some(range), _) => range,
        (None, Some(t)) if t > 1 => format!("{} of {t} episodes", eps.len()),
        (None, _) => format!(
            "{} {}",
            eps.len(),
            if eps.len() == 1 {
                "episode"
            } else {
                "episodes"
            }
        ),
    }
}

/// Grey notice for a library folder whose drive is not connected (a normal state).
pub(super) fn not_connected_notice(theme: &Theme, folder: &Path, kept: usize) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.0))
        .px(px(20.0))
        .py(px(32.0))
        .rounded(px(layout::PANEL_RADIUS))
        .border_1()
        .border_dashed()
        .border_color(theme.border_strong)
        .text_size(ui_size(layout::TEXT_BODY))
        .text_color(theme.text_muted)
        .child(
            icon(Icon::Offline)
                .size(px(22.0))
                .text_color(theme.text_faint),
        )
        .child(
            div()
                .text_size(ui_size(layout::TEXT_TITLE))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(format!("{} is not connected", folder.display())),
        )
        .when(kept > 0, |el| {
            el.child(format!(
                "{} {} saved until reconnected.",
                thousands(kept),
                if kept == 1 { "file" } else { "files" }
            ))
        })
}

impl Shell {
    /// SET-LIB-01: folders dropped on the Library page are added to the library.
    fn folder_drop_target(&mut self, el: Div, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let wash = theme.selected_bg();
        el.drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(wash))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                let dirs: Vec<PathBuf> = paths
                    .paths()
                    .iter()
                    .filter(|p| p.is_dir())
                    .cloned()
                    .collect();
                if dirs.is_empty() {
                    this.state.update(cx, |s, cx| {
                        s.flash("Drop folders, not files, to add them to the library.", true);
                        cx.notify();
                    });
                } else {
                    this.state
                        .update(cx, |s, cx| s.add_library_folders(dirs, cx));
                }
            }))
    }

    /// The counts of `index`, worked out again only for a new index or other folders.
    fn library_stats(
        &mut self,
        index: &Arc<LibraryIndex>,
        folders: &[PathBuf],
    ) -> Rc<LibraryStats> {
        if let Some(s) = &self.pages.browser.stats
            && same_index(&s.index, index)
            && s.folders == folders
        {
            return s.clone();
        }
        let kept = |r: &&LocalFileRow| r.shelved && !r.ignored;
        let stats = Rc::new(LibraryStats {
            index: Arc::downgrade(index),
            folders: folders.to_vec(),
            by_folder: folders.iter().map(|f| index.folder_stats(f)).collect(),
            anime: index.anime_ids().count(),
            kept: index.rows().iter().filter(kept).count(),
        });
        self.pages.browser.stats = Some(stats.clone());
        stats
    }

    /// The anime recognized in `folder` (or anywhere) by title, sorted again only when the
    /// index, the folder or a title changed.
    fn library_anime_lines(
        &mut self,
        index: &Arc<LibraryIndex>,
        folder: Option<&Path>,
        cx: &mut Context<Self>,
    ) -> Rc<AnimeLines> {
        let titles_version = self.state.read(cx).titles_version;
        if let Some(l) = &self.pages.browser.anime
            && same_index(&l.index, index)
            && l.folder.as_deref() == folder
            && l.titles_version == titles_version
        {
            return l.clone();
        }
        let mut ids = index.anime_in(folder);
        self.want_anime(ids.iter().copied(), cx);
        let state = self.state.read(cx);
        ids.sort_by_cached_key(|&id| title_for(state, id).to_lowercase());
        self.pages
            .items
            .set_order(Collection::Library, ids.clone(), 1);
        let lines = Rc::new(AnimeLines {
            index: Arc::downgrade(index),
            folder: folder.map(Path::to_path_buf),
            titles_version,
            ids,
        });
        self.pages.browser.anime = Some(lines.clone());
        lines
    }

    /// The whole Library page; it draws its own head like the anime page.
    pub(crate) fn library_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let (folders, index) = {
            let s = self.state.read(cx);
            (s.settings.library.folders.clone(), s.library().cloned())
        };
        if folders.is_empty() {
            let page = div().size_full().flex().flex_col();
            return self
                .folder_drop_target(page, &theme, cx)
                .child(self.library_empty(&theme, cx))
                .into_any_element();
        }
        if self.pages.browser.scope.is_some_and(|i| i >= folders.len()) {
            self.pages.browser.scope = None;
        }
        let ix = index.as_ref();
        let stats = ix.map(|ix| self.library_stats(ix, &folders));
        let stats = stats.as_deref();
        let view = match self.pages.browser.view {
            LibraryView::Anime => self.library_anime(&theme, &folders, ix, cx),
            LibraryView::Files => self.library_files(&theme, &folders, stats, window, cx),
            LibraryView::Unrecognized => self.library_unrecognized(&theme, &folders, ix, cx),
        };
        let rule_errors = self.state.read(cx).lib.rule_errors.len();
        let body = div()
            .flex()
            .flex_col()
            .pb(px(40.0))
            .child(self.library_head(&theme, ix, stats, cx))
            .when(rule_errors > 0, |el| {
                el.child(
                    div().px(px(GUTTER)).pb(px(20.0)).child(
                        seiton_ui::badge::notice_chip(
                            &theme,
                            true,
                            format!(
                                "{rule_errors} matching rule{} invalid and skipped in the last scan.",
                                if rule_errors == 1 { " is" } else { "s are" }
                            ),
                        )
                        .child(div().flex_1())
                        .child(
                            btn_ghost(&theme, "Open matching rules")
                                .id("library-rules")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_settings_at(SettingsPage::Library, cx);
                                })),
                        ),
                    ),
                )
            })
            .child(self.library_folder_cards(&theme, &folders, stats, cx))
            .child(self.library_tabs(&theme, ix, stats, cx))
            .child(div().px(px(GUTTER)).pt(px(24.0)).child(view));
        let page = div().size_full();
        self.folder_drop_target(page, &theme, cx)
            .child(seiton_ui::scroll::scroll_column(
                "library-scroll",
                &self.scroll,
                body,
            ))
            .into_any_element()
    }

    /// No folders yet: a drop zone that says what the library is for.
    fn library_empty(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let point = |label: &'static str| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    icon(Icon::Check)
                        .size(px(12.0))
                        .text_color(theme.text_faint),
                )
                .child(label)
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(GUTTER))
                    .pt(px(32.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Library"),
                    )
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_BODY))
                            .text_color(theme.text_muted)
                            .child("No folders yet"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(GUTTER))
                    .child(
                        div()
                            .max_w(px(580.0))
                            .w_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(10.0))
                            .px(px(28.0))
                            .py(px(36.0))
                            .rounded(px(layout::PALETTE_RADIUS))
                            .border_1()
                            .border_dashed()
                            .border_color(theme.border_strong)
                            .child(
                                div()
                                    .size(px(48.0))
                                    .rounded(px(layout::CARD_RADIUS))
                                    .bg(ink(0.06))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        icon(Icon::Folder)
                                            .size(px(22.0))
                                            .text_color(theme.text_muted),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(ui_size(layout::TEXT_TITLE))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child("Add the folders where your episodes are"),
                            )
                            .child(
                                div()
                                    .text_center()
                                    .text_size(ui_size(layout::TEXT_BODY))
                                    .text_color(theme.text_muted)
                                    .child(
                                        "Drop folders anywhere on this page or pick them. External drives are fine; their files are kept while the drive is unplugged.",
                                    ),
                            )
                            .child(
                                btn_primary(theme, "Add folder...")
                                    .id("library-add-empty")
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.add_library_folder(cx)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .justify_center()
                                    .gap(px(18.0))
                                    .pt(px(4.0))
                                    .text_size(ui_size(layout::TEXT_SMALL))
                                    .text_color(theme.text_faint)
                                    .child(point("Matches files to your list"))
                                    .child(point("Plays the next episode"))
                                    .child(point("Updates your progress")),
                            ),
                    ),
            )
    }

    /// Title, totals, the scan buttons and the scan state (LIBR-05, MATCH-16).
    fn library_head(
        &mut self,
        theme: &Theme,
        index: Option<&Arc<LibraryIndex>>,
        counts: Option<&LibraryStats>,
        cx: &mut Context<Self>,
    ) -> Div {
        let (busy, progress, summary) = {
            let s = self.state.read(cx);
            (s.library_busy, s.lib.progress, s.lib.summary.clone())
        };
        let stat = |n: usize, label: &'static str| {
            div()
                .flex()
                .flex_row()
                .items_baseline()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_TITLE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(thousands(n)),
                )
                .child(label)
        };
        let mut stats = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_baseline()
            .gap_x(px(18.0))
            .gap_y(px(4.0))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_muted);
        match index.zip(counts) {
            Some((ix, &LibraryStats { anime, kept, .. })) => {
                let n_files = ix.files().len() + ix.unmatched().len();
                stats = stats
                    .child(stat(n_files, if n_files == 1 { "file" } else { "files" }))
                    .child(stat(anime, "anime"))
                    .child(stat(ix.unmatched().len(), "not recognized"));
                if kept > 0 {
                    stats = stats.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                icon(Icon::Offline)
                                    .size(px(12.0))
                                    .text_color(theme.text_faint),
                            )
                            .child(format!(
                                "{} on drives that are not connected",
                                thousands(kept)
                            )),
                    );
                }
            }
            None => {
                stats = stats.child(if busy {
                    "Scanning..."
                } else {
                    "Not scanned yet"
                })
            }
        }

        // LIBR-05 scan menu: changed files (the main button), or everything again.
        let menu_open = self.pages.browser.menu == Some(LibraryMenu::Scan);
        let mut caret = div().relative().child(
            div()
                .id("library-scan-menu")
                .flex()
                .items_center()
                .px(px(8.0))
                .py(px(6.0))
                .h_full()
                .rounded_r(px(8.0))
                .border_l_1()
                .border_color(theme.on_solid.opacity(0.2))
                .bg(theme.solid)
                .cursor_pointer()
                .hover(|s| s.opacity(0.9))
                .child(
                    icon(Icon::ChevronDown)
                        .size(px(12.0))
                        .text_color(theme.on_solid),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.pages.browser.menu = match this.pages.browser.menu {
                        Some(LibraryMenu::Scan) => None,
                        _ => Some(LibraryMenu::Scan),
                    };
                    cx.notify();
                })),
        );
        if menu_open {
            let item = |key: &'static str, title: &'static str, hint: &'static str| {
                menu_row(theme, false).id(key).child(
                    div().flex().flex_col().child(title).child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .child(hint),
                    ),
                )
            };
            let card = popover_card(theme)
                .w(px(250.0))
                .child(
                    item(
                        "library-scan-changes",
                        "Scan for changes",
                        "Only new, moved or changed files",
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pages.browser.menu = None;
                        this.state.update(cx, |s, cx| s.scan_library(false, cx));
                    })),
                )
                .child(
                    item(
                        "library-rescan-all",
                        "Full rescan",
                        "Read and match every file again",
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pages.browser.menu = None;
                        this.state.update(cx, |s, cx| s.scan_library(true, cx));
                    })),
                );
            caret = caret.child(float(
                "library-scan-float",
                card,
                34.0,
                cx.listener(|this, _, _, cx| {
                    this.pages.browser.menu = None;
                    cx.notify();
                }),
            ));
        }
        let actions = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                btn_outline(theme, "Add folder...")
                    .id("library-add")
                    .on_click(cx.listener(|this, _, _, cx| this.add_library_folder(cx))),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .child(
                        btn_primary(
                            theme,
                            if busy {
                                "Scanning..."
                            } else {
                                "Scan for changes"
                            },
                        )
                        .rounded_l(px(8.0))
                        .rounded_r(px(0.0))
                        .when(busy, |el| el.opacity(0.6))
                        .id("library-scan")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |s, cx| s.scan_library(false, cx))
                        })),
                    )
                    .child(caret),
            );

        // MATCH-16: the running scan's stage, or what the last scan did.
        let scan_line = match (progress, summary) {
            (Some(stage), _) => Some(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(seiton_ui::loader::spinner(
                        "library-scan-spinner",
                        12.0,
                        theme.text_faint,
                    ))
                    .child(format!("{}... {}%", stage.label(), stage.percent()))
                    .child(div().w(px(140.0)).flex().child(super::progress_bar(
                        theme,
                        u32::from(stage.percent()),
                        Some(100),
                    ))),
            ),
            (None, Some(s)) => {
                let mut t = format!(
                    "Last scan: {} new or changed, {} kept",
                    thousands(s.parsed),
                    thousands(s.unchanged)
                );
                if s.removed > 0 {
                    t.push_str(&format!(", {} removed", thousands(s.removed)));
                }
                t.push_str(&format!(" \u{B7} {:.1} s", s.millis as f64 / 1000.0));
                Some(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            icon(Icon::Check)
                                .size(px(12.0))
                                .text_color(theme.text_faint),
                        )
                        .child(t),
                )
            }
            (None, None) => None,
        };

        let mut header = page_header("Library")
            .subtitle(stats)
            .action(actions)
            .bottom(layout::SPACE_XL);
        if let Some(line) = scan_line {
            header = header.subtitle(
                line.text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint),
            );
        }
        div().child(header)
    }

    /// LIBR-01: one card per folder plus "All folders"; a card sets what the views show.
    fn library_folder_cards(
        &mut self,
        theme: &Theme,
        folders: &[PathBuf],
        stats: Option<&LibraryStats>,
        cx: &mut Context<Self>,
    ) -> Div {
        let scope = self.pages.browser.scope;
        let card = |key: ElementId, selected: bool| {
            let strong = theme.border_strong;
            div()
                .id(key)
                .flex_basis(px(200.0))
                .flex_grow(1.0)
                .min_w(px(180.0))
                .max_w(px(360.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .px(px(18.0))
                .py(px(16.0))
                .rounded(px(layout::PANEL_RADIUS))
                .border_1()
                .cursor_pointer()
                .when(selected, |el| el.border_color(theme.accent).bg(ink(0.04)))
                .when(!selected, |el| {
                    el.border_color(theme.border)
                        .bg(theme.surface_card)
                        .hover(move |s| s.border_color(strong))
                })
        };
        let name = |label: String, faint: bool| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(ui_size(layout::TEXT_BODY))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(if faint { theme.text_muted } else { theme.text })
                .child(label)
        };
        let sub = || {
            div()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
        };

        let mut row = div()
            .px(px(GUTTER))
            .pb(px(28.0))
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(12.0));
        // "All folders" only means something with more than one.
        row = row.when(folders.len() > 1, |row| {
            row.child(
                card("library-scope-all".into(), scope.is_none())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(9.0))
                            .child(icon(Icon::Grid).size(px(16.0)).text_color(theme.text_muted))
                            .child(name("All folders".to_string(), false)),
                    )
                    .child(sub().child(format!(
                        "{} folder{}",
                        folders.len(),
                        if folders.len() == 1 { "" } else { "s" }
                    )))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pages.browser.scope = None;
                        cx.notify();
                    })),
            )
        });
        let busy = self.state.read(cx).library_busy;
        for (i, folder) in folders.iter().enumerate() {
            let offline = !self.state.read(cx).lib.folders.available(folder);
            let stats = stats.map(|s| &s.by_folder[i]);
            let detail = match stats {
                _ if offline => {
                    let kept = stats.map_or(0, |s| s.kept);
                    if kept == 0 {
                        "Not connected".to_string()
                    } else {
                        let word = if kept == 1 { "file" } else { "files" };
                        format!("Not connected \u{B7} {} {word} kept", thousands(kept))
                    }
                }
                Some(s) => {
                    let word = if s.files == 1 { "file" } else { "files" };
                    format!("{} {word} \u{B7} {} anime", thousands(s.files), s.anime)
                }
                None if busy => "Scanning\u{2026}".to_string(),
                None => "Not scanned yet".to_string(),
            };
            let menu_open = self.pages.browser.menu == Some(LibraryMenu::Folder(i));
            let mut more = div().relative().child(
                icon_button(theme, Icon::More, true)
                    .id(("library-folder-more", i))
                    .when(!menu_open, |el| {
                        el.tooltip(seiton_ui::dialog::text_tooltip("Folder options"))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.pages.browser.menu = match this.pages.browser.menu {
                            Some(LibraryMenu::Folder(j)) if j == i => None,
                            _ => Some(LibraryMenu::Folder(i)),
                        };
                        cx.notify();
                    })),
            );
            if menu_open {
                let (open, remove) = (folder.clone(), folder.clone());
                let menu = popover_card(theme)
                    .w(px(220.0))
                    .child(
                        menu_row(theme, false)
                            .id(("library-folder-open", i))
                            .child(
                                icon(Icon::Folder)
                                    .size(px(14.0))
                                    .text_color(theme.text_faint),
                            )
                            .child("Open in file manager")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pages.browser.menu = None;
                                if let Err(e) = seiton_platform::shell::open_path(&open) {
                                    this.state.update(cx, |s, cx| {
                                        s.flash(format!("Could not open the folder: {e}"), true);
                                        cx.notify();
                                    });
                                }
                                cx.notify();
                            })),
                    )
                    .child(menu_separator())
                    .child(
                        menu_row(theme, false)
                            .id(("library-folder-remove", i))
                            .text_color(theme.danger)
                            .child(icon(Icon::Trash).size(px(14.0)).text_color(theme.danger))
                            .child("Remove from library")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pages.browser.menu = None;
                                this.pages.browser.scope = None;
                                this.state
                                    .update(cx, |s, cx| s.remove_library_folder(&remove, cx));
                            })),
                    );
                more = more.child(float(
                    ("library-folder-float", i),
                    menu,
                    28.0,
                    cx.listener(|this, _, _, cx| {
                        this.pages.browser.menu = None;
                        cx.notify();
                    }),
                ));
            }
            // The only folder has nothing to choose between and the header already counts it:
            // a slim line with its path and menu.
            let only = folders.len() == 1;
            row = row.child(
                card(("library-scope", i).into(), !only && scope == Some(i))
                    .when(only, |el| el.py(px(10.0)).cursor_default())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(9.0))
                            .child(
                                icon(if offline { Icon::Offline } else { Icon::Folder })
                                    .size(px(16.0))
                                    .text_color(if offline {
                                        theme.text_faint
                                    } else {
                                        theme.text_muted
                                    }),
                            )
                            .child(name(folder.display().to_string(), offline))
                            .child(more),
                    )
                    .when(!only || offline, |el| el.child(sub().child(detail)))
                    .when(!only, |el| {
                        el.on_click(cx.listener(move |this, _, _, cx| {
                            this.pages.browser.scope = Some(i);
                            this.pages.browser.selected = None;
                            cx.notify();
                        }))
                    }),
            );
        }
        // Adding a folder is the header's button; a tile here would say it twice.
        row
    }

    /// Anime / Files / Not recognized, with counts for the current scope.
    fn library_tabs(
        &mut self,
        theme: &Theme,
        index: Option<&Arc<LibraryIndex>>,
        stats: Option<&LibraryStats>,
        cx: &mut Context<Self>,
    ) -> Div {
        let scope = self.pages.browser.scope;
        let (anime, unmatched) = match (index.zip(stats), scope) {
            (Some((_, s)), Some(i)) => (Some(s.by_folder[i].anime), Some(s.by_folder[i].unmatched)),
            (Some((ix, s)), None) => (Some(s.anime), Some(ix.unmatched().len())),
            (None, _) => (None, None),
        };
        let current = self.pages.browser.view;
        let mut tabs = underline_bar(theme, "library-tabs").border_b_0();
        for (n, (view, label, count)) in [
            (LibraryView::Anime, "Anime", anime),
            (LibraryView::Files, "Files", None),
            (LibraryView::Unrecognized, "Not recognized", unmatched),
        ]
        .into_iter()
        .enumerate()
        {
            tabs = tabs.child(
                underline_tab(theme, "library-tabs", n, label, count, view == current)
                    .id(("library-tab", n))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pages.browser.view = view;
                        cx.notify();
                    })),
            );
        }
        div()
            .mx(px(GUTTER))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.0))
            .border_b_1()
            .border_color(theme.border)
            // The selected folder card above already says which folders are shown.
            .child(tabs)
    }

    /// The Anime view: each recognized anime with its cover, list status, an episode strip
    /// and Play for the next episode when its file is here (LIBR-04).
    fn library_anime(
        &mut self,
        theme: &Theme,
        folders: &[PathBuf],
        index: Option<&Arc<LibraryIndex>>,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(index) = index else {
            return div()
                .text_size(ui_size(layout::TEXT_BODY))
                .text_color(theme.text_muted)
                .child(if self.state.read(cx).library_busy {
                    "Scanning..."
                } else {
                    "Not scanned yet."
                });
        };
        let scope = self.pages.browser.scope.and_then(|i| folders.get(i));
        let lines = self.library_anime_lines(index, scope.map(PathBuf::as_path), cx);
        if lines.ids.is_empty() {
            return div()
                .py(px(24.0))
                .text_size(ui_size(layout::TEXT_BODY))
                .text_color(theme.text_muted)
                .child(if scope.is_some() {
                    "No anime recognized in this folder yet."
                } else {
                    "No recognized anime."
                });
        }

        let swatch = |label: &'static str, el: Div| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(el.w(px(10.0)).h(px(6.0)).rounded(px(2.0)))
                .child(label)
        };
        let legend = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_x(px(14.0))
            .gap_y(px(4.0))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_faint)
            .child(swatch("Watched", div().bg(theme.accent_strong)))
            .child(swatch(
                "Up next",
                div()
                    .border_1()
                    .border_color(theme.accent_strong)
                    .bg(theme.accent_strong.opacity(0.25)),
            ))
            .child(swatch(
                "File here",
                div().border_1().border_color(theme.accent.opacity(0.45)),
            ))
            .child(swatch("No file", div().bg(ink(0.06))));

        let index = index.clone();
        let rows = windowed_rows(
            lines.ids.len(),
            px(ROW_H),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let theme = Theme::of(cx).clone();
                range
                    .map(|i| this.library_anime_row(&theme, i, lines.ids[i], &index, cx))
                    .collect()
            }),
        );
        let list = div()
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .overflow_hidden()
            .child(rows);
        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(legend)
            .child(list)
    }

    /// Row `i` of the Anime view.
    fn library_anime_row(
        &mut self,
        theme: &Theme,
        i: usize,
        id: AnimeId,
        index: &LibraryIndex,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Asked for with the whole list; a read that failed is tried again here.
        self.want_anime([id], cx);
        let eps = index.episodes(id);
        let state = self.state.read(cx);
        let row = state.row(id);
        let title = title_for(state, id);
        let group = row.map(|r| r.entry.status.group());
        let progress = row.map_or(0, |r| r.entry.progress);
        let anime = state.anime(id);
        let total = anime.and_then(|a| a.episodes).filter(|n| *n > 0);
        let cover = anime.and_then(|a| a.cover_url.clone());
        let source = cover.and_then(|url| poster_for_url(&self.state, &url, cx));
        let on_list = group.is_some();
        let next = progress + 1;
        let next_here = on_list
            && group != Some(ListGroup::Completed)
            && total.is_none_or(|t| next <= t)
            && eps.contains(&next);
        let length = total.unwrap_or_else(|| eps.last().copied().unwrap_or(0).max(progress));

        let status = match group {
            Some(g) => {
                let dot = match g {
                    ListGroup::Watching => theme.accent,
                    ListGroup::Completed => theme.success,
                    _ => theme.text_faint,
                };
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(div().size(px(7.0)).rounded_full().bg(dot))
                    .child(g.name())
            }
            None => div().child(seiton_ui::badge::badge(theme, "Not on list")),
        };
        let strip = (length > 0 && length <= MAX_STRIP).then(|| {
            div()
                .h(px(14.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .children((1..=length).map(|e| {
                    let here = eps.contains(&e);
                    let seg = div().flex_1().h(px(8.0)).rounded(px(2.0));
                    if on_list && e <= progress {
                        seg.bg(theme.accent_strong)
                    } else if next_here && e == next {
                        seg.h(px(14.0))
                            .border_1()
                            .border_color(theme.accent_strong)
                            .bg(theme.accent_strong.opacity(0.25))
                    } else if here {
                        seg.border_1().border_color(theme.accent.opacity(0.45))
                    } else {
                        seg.bg(ink(0.05))
                    }
                }))
        });
        // Too long for segments: the same accent progress as one bar, so no row loses it.
        let strip = strip.or_else(|| {
            (length > MAX_STRIP).then(|| {
                div().h(px(14.0)).flex().items_center().child(
                    div()
                        .w_full()
                        .h(px(8.0))
                        .rounded(px(2.0))
                        .bg(ink(0.05))
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(
                                    (progress as f32 / length as f32).clamp(0.0, 1.0),
                                ))
                                .rounded(px(2.0))
                                .bg(theme.accent_strong),
                        ),
                )
            })
        });
        // #109: the shared row (checkbox, cover, title, status line) with the library's
        // episode strip and progress as cells; #104 click rules, Library selection.
        let scope = ItemScope::In(Collection::Library);
        let model = AnimeRowModel {
            id,
            key: "library-anime",
            title,
            poster: source,
            playing: is_playing(self.state.read(cx), id),
            state: self.item_state(id, scope),
            pad_left: 0.0,
            pad_right: 16.0,
            height: ROW_H,
        };
        let mut cells: Vec<AnyElement> = vec![
            div()
                .flex_grow(1.0)
                .flex_basis(px(160.0))
                .min_w(px(160.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .children(strip)
                .child(
                    div()
                        .truncate()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_faint)
                        .child(episode_summary(eps, total)),
                )
                .into_any_element(),
            div()
                .w(px(72.0))
                .flex_none()
                .flex()
                .justify_end()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .child(if on_list {
                    match total {
                        Some(t) => format!("{progress} / {t}"),
                        None => progress.to_string(),
                    }
                } else {
                    "\u{2013}".to_string()
                })
                .into_any_element(),
        ];
        let play_slot = div().w(px(28.0)).flex_none();
        cells.push(if next_here {
            // Quiet until hovered: a plate on every row would mean no row stands out.
            let (solid, on_solid, muted) = (theme.solid, theme.on_solid, theme.text_muted);
            play_slot
                .child(
                    div()
                        .id(("library-anime-play", i))
                        .group("library-play")
                        .size(px(28.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_1()
                        .cursor_pointer()
                        .border_color(theme.border_strong)
                        .text_color(muted)
                        .hover(move |s| s.bg(solid).border_color(solid).text_color(on_solid))
                        .tooltip(seiton_ui::dialog::text_tooltip("Play the next episode"))
                        .child(
                            icon(Icon::Play)
                                .size(px(11.0))
                                .text_color(muted)
                                .group_hover("library-play", move |s| s.text_color(on_solid)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.state.update(cx, |s, cx| s.play_episode(id, next, cx));
                        })),
                )
                .into_any_element()
        } else {
            play_slot.into_any_element()
        });
        let checked = model.state.checked;
        let slots = RowSlots {
            check: Some(Self::check_slot(
                theme,
                id,
                Collection::Library,
                checked,
                false,
                cx,
            )),
            subline: Some(
                status
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .into_any_element(),
            ),
            trailing: None,
            cells,
            preview: Some(self.preview_fn(id, cx)),
            title_tip: None,
        };
        Self::item_events(anime_row(theme, &model, slots), id, scope, cx).into_any_element()
    }

    /// The Not recognized view: what the parser read from each file, and the ways to fix it.
    fn library_unrecognized(
        &mut self,
        theme: &Theme,
        folders: &[PathBuf],
        index: Option<&Arc<LibraryIndex>>,
        cx: &mut Context<Self>,
    ) -> Div {
        let scope = self.pages.browser.scope.and_then(|i| folders.get(i));
        let paths: &[PathBuf] = index.map_or(&[], |ix| match scope {
            Some(folder) => ix.unmatched_in(folder),
            None => ix.unmatched(),
        });
        let accent = theme.accent;
        let tip = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .px(px(14.0))
            .py(px(12.0))
            .rounded(px(layout::CONTROL_RADIUS))
            .bg(ink(0.04))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_muted)
            .child(icon(Icon::Info).size(px(14.0)).text_color(theme.text_faint))
            .child("Add a matching rule in")
            .child(
                div()
                    .id("library-rules-link")
                    .text_color(accent)
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.8))
                    .child("Settings \u{203a} Library")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_settings_at(SettingsPage::Library, cx);
                    })),
            );
        if index.is_none() || paths.is_empty() {
            let busy = self.state.read(cx).library_busy;
            let msg = if index.is_some() {
                "No unrecognized files."
            } else if busy {
                "Scanning\u{2026}"
            } else {
                "Not scanned yet."
            };
            return div().flex().flex_col().gap(px(16.0)).child(
                div()
                    .py(px(24.0))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child(msg),
            );
        }
        let total = paths.len();
        let mut list = div()
            .flex()
            .flex_col()
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .overflow_hidden();
        for (i, path) in paths.iter().take(MAX_UNRECOGNIZED).enumerate() {
            let parsed = index
                .and_then(|ix| ix.row(path))
                .map(ParsedName::of)
                .map(|p| p.summary())
                .unwrap_or_default();
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            let dir = path
                .parent()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let renaming = self
                .pages
                .browser
                .renaming
                .as_ref()
                .filter(|(p, _)| p == path)
                .map(|(_, e)| e.clone());
            let title: AnyElement = match renaming {
                Some(input) => self
                    .rename_field(theme, format!("library-unrec-rename-{i}"), &input, cx)
                    .into_any_element(),
                None => div()
                    .truncate()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(name)
                    .into_any_element(),
            };
            let (matching, ignore, rename, reveal) =
                (path.clone(), path.clone(), path.clone(), path.clone());
            let actions = div()
                .flex()
                .flex_row()
                .flex_none()
                .gap(px(2.0))
                .opacity(0.0)
                .group_hover("library-unrec", |s| s.opacity(1.0))
                .child(
                    btn_ghost(theme, "Match...")
                        .id(("library-unrec-match", i))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_match_dialog(matching.clone(), window, cx);
                        })),
                )
                .child(
                    btn_ghost(theme, "Ignore")
                        .id(("library-unrec-ignore", i))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state
                                .update(cx, |s, cx| s.file_action(&ignore, FileAction::Ignore, cx));
                        })),
                )
                .child(
                    btn_ghost(theme, "Rename")
                        .id(("library-unrec-rename", i))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.start_rename(rename.clone(), window, cx);
                        })),
                )
                .child(
                    btn_ghost(theme, "Show in folder")
                        .id(("library-unrec-reveal", i))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Err(e) = seiton_platform::shell::open_path(&reveal) {
                                this.state.update(cx, |s, cx| {
                                    s.flash(format!("Could not open the folder: {e}"), true);
                                    cx.notify();
                                });
                            }
                        })),
                );
            list = list.child(
                div()
                    .group("library-unrec")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(20.0))
                    .px(px(16.0))
                    .py(px(14.0))
                    .hover(|s| s.bg(wash(0.04)))
                    .when(i > 0, |el| el.border_t_1().border_color(hairline(0.05)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(title)
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .gap_x(px(10.0))
                                    .text_size(ui_size(layout::TEXT_SMALL))
                                    .text_color(theme.text_faint)
                                    .child(parsed)
                                    .child(dir),
                            ),
                    )
                    .child(actions),
            );
        }
        let mut out = div().flex().flex_col().gap(px(16.0)).child(tip).child(list);
        if total > MAX_UNRECOGNIZED {
            out = out.child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child(format!("Showing {MAX_UNRECOGNIZED} of {total}.")),
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thousands_separators() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1446), "1,446");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }

    #[test]
    fn episode_summaries() {
        assert_eq!(
            episode_summary(&[1, 2, 3], Some(12)),
            "Episodes 1-3 \u{B7} 3 of 12"
        );
        assert_eq!(episode_summary(&[1, 3], None), "2 episodes");
        assert_eq!(episode_summary(&[1], Some(1)), "Episode 1");
    }
}
