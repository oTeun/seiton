//! Library page (LIBR-01/05/08, MATCH-16): the library folders as cards that also pick the
//! scope, the scan state, and three views of what the episode index recognized: Anime, Files
//! (the file browser, see `library_browser`) and Not recognized.

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, Context, Div, ElementId, ExternalPaths, InteractiveElement as _, IntoElement as _,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use seiton_core::format::format_episode_range;
use seiton_core::{AnimeId, ListGroup};
use seiton_library::LibraryIndex;
use seiton_store::FileAction;
use seiton_ui::anime::{AnimeRowModel, ROW_H, RowSlots, anime_row};
use seiton_ui::button::{btn_ghost, btn_primary, icon_button};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{float, menu_row, menu_separator, popover_card};
use seiton_ui::theme::{Theme, hairline, ink, layout, wash};
use seiton_ui::typography::ui_size;

use super::anime_item::{Collection, ItemScope};
use super::library_browser::{LibraryMenu, LibraryView, ParsedName, btn_outline};
use super::list_library::is_playing;
use super::settings::SettingsPage;
use crate::shell::Shell;
use crate::state::OrLog;

/// Side padding of the Library page (wider than the shared page frame).
const GUTTER: f32 = 32.0;
/// Longest series that still gets an episode strip; longer ones show the range only.
const MAX_STRIP: u32 = 60;
/// Most Not recognized rows drawn at once.
const MAX_UNRECOGNIZED: usize = 200;

/// What the index knows about one library folder.
#[derive(Default)]
struct FolderStats {
    /// Recognized and unrecognized episode files.
    files: usize,
    anime: usize,
    unmatched: usize,
    /// Files kept while the folder's drive is not connected.
    kept: usize,
}

fn folder_stats(index: &LibraryIndex, folder: &Path) -> FolderStats {
    let mut anime: Vec<AnimeId> = index
        .files()
        .iter()
        .filter(|f| f.path.starts_with(folder))
        .map(|f| f.anime_id)
        .collect();
    let recognized = anime.len();
    anime.sort();
    anime.dedup();
    let unmatched = index
        .unmatched()
        .iter()
        .filter(|p| p.starts_with(folder))
        .count();
    let kept = index
        .rows()
        .iter()
        .filter(|r| r.shelved && !r.ignored && Path::new(&r.root) == folder)
        .count();
    FolderStats {
        files: recognized + unmatched,
        anime: anime.len(),
        unmatched,
        kept,
    }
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
    let range = match (eps.first(), eps.last()) {
        (Some(a), Some(b)) if eps.len() as u32 == b - a + 1 => {
            if a == b {
                format!("Episode {a}")
            } else {
                format!("Episodes {}", format_episode_range(*a, *b))
            }
        }
        _ => format!("{} episodes", eps.len()),
    };
    match total {
        Some(t) if t > 1 => format!("{range} \u{B7} {} of {t}", eps.len()),
        _ => range,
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
        .child(format!(
            "Its {kept} file{} and their matches are kept and come back when the drive does.",
            if kept == 1 { "" } else { "s" }
        ))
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

    /// The whole Library page; it draws its own head like the anime page.
    pub(crate) fn library_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let (folders, index) = {
            let s = self.state.read(cx);
            (s.settings.library.folders.clone(), s.library.clone())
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
        let ix = index.as_deref();
        let view = match self.pages.browser.view {
            LibraryView::Anime => self.library_anime(&theme, &folders, ix, cx),
            LibraryView::Files => self.library_files(&theme, window, cx),
            LibraryView::Unrecognized => self.library_unrecognized(&theme, &folders, ix, cx),
        };
        let rule_errors = self.state.read(cx).lib.rule_errors.len();
        let body = div()
            .flex()
            .flex_col()
            .pb(px(40.0))
            .child(self.library_head(&theme, ix, cx))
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
            .child(self.library_folder_cards(&theme, &folders, ix, cx))
            .child(self.library_tabs(&theme, &folders, ix, cx))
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
                            .rounded(px(14.0))
                            .border_1()
                            .border_dashed()
                            .border_color(theme.border_strong)
                            .child(
                                div()
                                    .size(px(48.0))
                                    .rounded(px(12.0))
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
        index: Option<&LibraryIndex>,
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
        match index {
            Some(ix) => {
                let kept = ix.rows().iter().filter(|r| r.shelved && !r.ignored).count();
                stats = stats
                    .child(stat(
                        ix.files().len() + ix.unmatched().len(),
                        "episode files",
                    ))
                    .child(stat(ix.anime_ids().count(), "anime"))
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

        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_end()
            .justify_between()
            .gap(px(16.0))
            .px(px(GUTTER))
            .pt(px(32.0))
            .pb(px(24.0))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Library"),
                    )
                    .child(stats),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(8.0))
                    .child(actions)
                    .children(scan_line.map(|l| {
                        l.text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                    })),
            )
    }

    /// LIBR-01: one card per folder plus "All folders"; a card sets what the views show.
    fn library_folder_cards(
        &mut self,
        theme: &Theme,
        folders: &[PathBuf],
        index: Option<&LibraryIndex>,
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
                .when(selected, |el| {
                    el.border_color(theme.accent.opacity(0.45))
                        .bg(theme.accent.opacity(0.08))
                })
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
        row = row.child(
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
        );
        for (i, folder) in folders.iter().enumerate() {
            let offline = !folder.is_dir();
            let stats = index.map(|ix| folder_stats(ix, folder));
            let detail = match &stats {
                _ if offline => format!(
                    "Not connected \u{B7} {} files kept",
                    thousands(stats.as_ref().map_or(0, |s| s.kept))
                ),
                Some(s) => format!("{} files \u{B7} {} anime", thousands(s.files), s.anime),
                None => "Not scanned yet".to_string(),
            };
            let menu_open = self.pages.browser.menu == Some(LibraryMenu::Folder(i));
            let mut more = div().relative().child(
                icon_button(theme, Icon::More, true)
                    .id(("library-folder-more", i))
                    .tooltip(seiton_ui::dialog::text_tooltip("Folder options"))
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
            row = row.child(
                card(("library-scope", i).into(), scope == Some(i))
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
                    .child(sub().child(detail))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pages.browser.scope = Some(i);
                        this.pages.browser.selected = None;
                        cx.notify();
                    })),
            );
        }
        let faint = theme.text_faint;
        let text = theme.text;
        row.child(
            div()
                .id("library-add-card")
                .flex_basis(px(150.0))
                .flex_none()
                .min_w(px(150.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .px(px(18.0))
                .py(px(16.0))
                .rounded(px(layout::PANEL_RADIUS))
                .border_1()
                .border_dashed()
                .border_color(theme.border_strong)
                .cursor_pointer()
                .text_color(faint)
                .hover(move |s| s.text_color(text))
                .child(icon(Icon::Plus).size(px(14.0)))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_BODY))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child("Add folder"),
                )
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .child("or drop folders anywhere on this page"),
                )
                .on_click(cx.listener(|this, _, _, cx| this.add_library_folder(cx))),
        )
    }

    /// Anime / Files / Not recognized, with counts for the current scope.
    fn library_tabs(
        &mut self,
        theme: &Theme,
        folders: &[PathBuf],
        index: Option<&LibraryIndex>,
        cx: &mut Context<Self>,
    ) -> Div {
        let scope = self.pages.browser.scope.and_then(|i| folders.get(i));
        let (anime, unmatched) = match (index, scope) {
            (Some(ix), Some(folder)) => {
                let s = folder_stats(ix, folder);
                (Some(s.anime), Some(s.unmatched))
            }
            (Some(ix), None) => (Some(ix.anime_ids().count()), Some(ix.unmatched().len())),
            (None, _) => (None, None),
        };
        let current = self.pages.browser.view;
        let mut tabs = div().flex().flex_row().items_end().gap(px(24.0));
        for (n, (view, label, count)) in [
            (LibraryView::Anime, "Anime", anime),
            (LibraryView::Files, "Files", None),
            (LibraryView::Unrecognized, "Not recognized", unmatched),
        ]
        .into_iter()
        .enumerate()
        {
            let active = view == current;
            let text = theme.text;
            tabs = tabs.child(
                div()
                    .id(("library-tab", n))
                    .flex()
                    .flex_col()
                    .cursor_pointer()
                    .text_color(if active { text } else { theme.text_muted })
                    .hover(move |s| s.text_color(text))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .py(px(11.0))
                            .text_size(ui_size(layout::TEXT_BODY))
                            .when(active, |el| el.font_weight(gpui::FontWeight::MEDIUM))
                            .child(label)
                            .children(count.map(|c| {
                                div()
                                    .text_size(ui_size(layout::TEXT_SMALL))
                                    .font_weight(gpui::FontWeight::NORMAL)
                                    .text_color(theme.text_faint)
                                    .child(thousands(c))
                            })),
                    )
                    .child(
                        div()
                            .h(px(2.0))
                            .rounded_full()
                            .when(active, |el| el.bg(text)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pages.browser.view = view;
                        cx.notify();
                    })),
            );
        }
        let showing = match scope {
            Some(folder) => format!("Showing {}", folder.display()),
            None => "Showing all folders".to_string(),
        };
        div()
            .mx(px(GUTTER))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.0))
            .border_b_1()
            .border_color(theme.border)
            .child(tabs)
            .child(div().flex_1())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child(showing),
            )
    }

    /// The Anime view: each recognized anime with its cover, list status, an episode strip
    /// and Play for the next episode when its file is here (LIBR-04).
    fn library_anime(
        &mut self,
        theme: &Theme,
        folders: &[PathBuf],
        index: Option<&LibraryIndex>,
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
        let scope = self
            .pages
            .browser
            .scope
            .and_then(|i| folders.get(i))
            .cloned();
        let mut ids: Vec<AnimeId> = index
            .files()
            .iter()
            .filter(|f| scope.as_ref().is_none_or(|s| f.path.starts_with(s)))
            .map(|f| f.anime_id)
            .collect();
        ids.sort();
        ids.dedup();

        struct Line {
            id: AnimeId,
            title: String,
            group: Option<ListGroup>,
            progress: u32,
            total: Option<u32>,
            eps: Vec<u32>,
            anime: Option<seiton_core::Anime>,
        }
        let mut lines: Vec<Line> = {
            let state = self.state.read(cx);
            ids.into_iter()
                .map(|id| {
                    let row = state.row(id);
                    let anime = row
                        .map(|r| r.anime.clone())
                        .or_else(|| state.services.store.get_anime(id).or_log("the anime"));
                    let title = row
                        .map(|r| r.title.to_string())
                        .or_else(|| anime.as_ref().map(|a| state.title_of(a).to_string()))
                        .unwrap_or_else(|| format!("#{id}"));
                    let mut eps = index.available(id);
                    eps.sort_unstable();
                    eps.dedup();
                    Line {
                        id,
                        title,
                        group: row.map(|r| r.entry.status.group()),
                        progress: row.map_or(0, |r| r.entry.progress),
                        total: anime.as_ref().and_then(|a| a.episodes).filter(|n| *n > 0),
                        eps,
                        anime,
                    }
                })
                .collect()
        };
        lines.sort_by_key(|l| l.title.to_lowercase());
        if lines.is_empty() {
            return div()
                .py(px(24.0))
                .text_size(ui_size(layout::TEXT_BODY))
                .text_color(theme.text_muted)
                .child("No anime recognized in this folder yet.");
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
            .child(swatch("Up next", div().bg(theme.solid)))
            .child(swatch(
                "File here",
                div().border_1().border_color(theme.accent.opacity(0.45)),
            ))
            .child(swatch("No file", div().bg(ink(0.06))));

        let mut list = div()
            .flex()
            .flex_col()
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .overflow_hidden();
        let mut order = Vec::with_capacity(lines.len());
        for (i, l) in lines.into_iter().enumerate() {
            let source = l.anime.as_ref().and_then(|a| self.poster_of(a, cx));
            let id = l.id;
            let on_list = l.group.is_some();
            let next = l.progress + 1;
            let next_here = on_list
                && l.group != Some(ListGroup::Completed)
                && l.total.is_none_or(|t| next <= t)
                && l.eps.contains(&next);
            let length = l
                .total
                .unwrap_or_else(|| l.eps.last().copied().unwrap_or(0).max(l.progress));

            let status = match l.group {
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
                        let here = l.eps.contains(&e);
                        let seg = div().flex_1().h(px(8.0)).rounded(px(2.0));
                        if on_list && e <= l.progress {
                            seg.bg(theme.accent_strong)
                        } else if next_here && e == next {
                            seg.h(px(14.0)).bg(theme.solid)
                        } else if here {
                            seg.border_1().border_color(theme.accent.opacity(0.45))
                        } else {
                            seg.bg(ink(0.05))
                        }
                    }))
            });
            // #109: the shared row (checkbox, cover, title, status line) with the library's
            // episode strip and progress as cells; #104 click rules, Library selection.
            let scope = ItemScope::In(Collection::Library);
            let model = AnimeRowModel {
                id,
                key: "library-anime",
                title: l.title.into(),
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
                            .child(episode_summary(&l.eps, l.total)),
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
                        match l.total {
                            Some(t) => format!("{} / {t}", l.progress),
                            None => l.progress.to_string(),
                        }
                    } else {
                        "\u{2013}".to_string()
                    })
                    .into_any_element(),
            ];
            let play_slot = div().w(px(28.0)).flex_none();
            cells.push(if next_here {
                let filled = l.group == Some(ListGroup::Watching);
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
                            .when(filled, |el| {
                                el.bg(solid).border_color(solid).text_color(on_solid)
                            })
                            .when(!filled, |el| {
                                el.border_color(theme.border_strong)
                                    .text_color(muted)
                                    .hover(move |s| {
                                        s.bg(solid).border_color(solid).text_color(on_solid)
                                    })
                            })
                            .tooltip(seiton_ui::dialog::text_tooltip("Play the next episode"))
                            .child(
                                icon(Icon::Play)
                                    .size(px(11.0))
                                    .text_color(if filled { on_solid } else { muted })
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
            order.push(id);
            list = list.child(Self::item_events(
                anime_row(theme, &model, slots),
                id,
                scope,
                cx,
            ));
        }
        self.pages.items.set_order(Collection::Library, order, 1);
        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(legend)
            .child(list)
    }

    /// The Not recognized view: what the parser read from each file, and the ways to fix it.
    fn library_unrecognized(
        &mut self,
        theme: &Theme,
        folders: &[PathBuf],
        index: Option<&LibraryIndex>,
        cx: &mut Context<Self>,
    ) -> Div {
        let scope = self
            .pages
            .browser
            .scope
            .and_then(|i| folders.get(i))
            .cloned();
        let paths: Vec<PathBuf> = index
            .map(|ix| {
                ix.unmatched()
                    .iter()
                    .filter(|p| scope.as_ref().is_none_or(|s| p.starts_with(s)))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let accent = theme.accent;
        let tip = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .px(px(14.0))
            .py(px(12.0))
            .rounded(px(8.0))
            .bg(ink(0.04))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_muted)
            .child(icon(Icon::Info).size(px(14.0)).text_color(theme.text_faint))
            .child("Seiton could not tie these files to an anime. Rename a file so its title is clearer, or add a rule in")
            .child(
                div()
                    .id("library-rules-link")
                    .text_color(accent)
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.8))
                    .child("Settings > Library")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_settings_at(SettingsPage::Library, cx);
                    })),
            )
            .child("then scan again. Ignore hides a file for good.");
        if paths.is_empty() {
            return div().flex().flex_col().gap(px(16.0)).child(
                div()
                    .py(px(24.0))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child("Nothing here. Every file was recognized."),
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
        for (i, path) in paths.into_iter().take(MAX_UNRECOGNIZED).enumerate() {
            let parsed = index
                .and_then(|ix| ix.row(&path))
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
                .filter(|(p, _)| *p == path)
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
            let (ignore, rename, reveal) = (path.clone(), path.clone(), path.clone());
            let actions = div()
                .flex()
                .flex_row()
                .flex_none()
                .gap(px(2.0))
                .opacity(0.0)
                .group_hover("library-unrec", |s| s.opacity(1.0))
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
