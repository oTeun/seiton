//! Library page: manage library folders (LIBR-01) and see what the episode index recognized
//! (the full file browser, LIBR-08, comes later).

use std::path::{Path, PathBuf};

use gpui::{
    Context, Div, ElementId, ExternalPaths, InteractiveElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use seiton_core::format::format_episode_range;
use seiton_library::LibraryIndex;
use seiton_ui::button::{btn_ghost, btn_primary, icon_button};
use seiton_ui::icons::Icon;
use seiton_ui::theme::{Theme, hairline, layout};
use seiton_ui::typography::ui_size;

use super::settings::settings_card;
use super::{empty_state, section_title};
use crate::shell::Shell;

/// Per-folder counts from the index: (episode files, distinct anime, unrecognized files).
fn folder_counts(index: &LibraryIndex, folder: &Path) -> (usize, usize, usize) {
    let mut anime: Vec<_> = index
        .files()
        .iter()
        .filter(|f| f.path.starts_with(folder))
        .map(|f| f.anime_id)
        .collect();
    let files = anime.len();
    anime.sort();
    anime.dedup();
    let unmatched = index
        .unmatched()
        .iter()
        .filter(|p| p.starts_with(folder))
        .count();
    (files, anime.len(), unmatched)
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

    fn folder_row(
        &mut self,
        theme: &Theme,
        i: usize,
        folder: PathBuf,
        index: Option<&LibraryIndex>,
        cx: &mut Context<Self>,
    ) -> Div {
        let missing = !folder.exists();
        let detail = if missing {
            "Not available right now (unplugged or unmounted?)".to_string()
        } else {
            match index.map(|ix| folder_counts(ix, &folder)) {
                Some((files, anime, unmatched)) => {
                    let mut t = format!(
                        "{files} episode{} of {anime} anime",
                        if files == 1 { "" } else { "s" }
                    );
                    if unmatched > 0 {
                        t.push_str(&format!(" · {unmatched} not recognized"));
                    }
                    t
                }
                None => "Not scanned yet".to_string(),
            }
        };
        let open = folder.clone();
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .px(px(16.0))
            .py(px(10.0))
            .border_b_1()
            .border_color(hairline(0.06))
            .child(
                seiton_ui::icons::icon(Icon::Folder)
                    .size(px(18.0))
                    .text_color(if missing {
                        theme.warning
                    } else {
                        theme.text_muted
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .truncate()
                            .text_size(ui_size(layout::TEXT_BODY))
                            .child(folder.display().to_string()),
                    )
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(if missing {
                                theme.warning
                            } else {
                                theme.text_muted
                            })
                            .child(detail),
                    ),
            )
            .child(
                btn_ghost(theme, "Open")
                    .id(ElementId::from(SharedString::from(format!("lib-open-{i}"))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Err(e) = seiton_platform::shell::open_path(&open) {
                            this.state.update(cx, |s, cx| {
                                s.flash(format!("Could not open the folder: {e}"), true);
                                cx.notify();
                            });
                        }
                    })),
            )
            .child(
                icon_button(theme, Icon::Trash, true)
                    .id(ElementId::from(SharedString::from(format!("lib-del-{i}"))))
                    .tooltip(seiton_ui::dialog::text_tooltip("Remove from the library"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state
                            .update(cx, |s, cx| s.remove_library_folder(&folder, cx))
                    })),
            )
    }

    pub(crate) fn library_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let (folders, busy, index) = {
            let state = self.state.read(cx);
            (
                state.settings.library.folders.clone(),
                state.library_busy,
                state.library.clone(),
            )
        };
        if folders.is_empty() {
            let empty = div()
                .flex()
                .flex_col()
                .items_center()
                .rounded(px(layout::PANEL_RADIUS));
            return self.folder_drop_target(empty, theme, cx).child(empty_state(
                theme,
                Icon::Folder,
                "No library folders",
                "Add or drop the folders where your anime episodes are. Seiton matches the files to your list, plays the next episode and updates your progress.",
            ))
            .child(
                btn_primary(theme, "Add folder...")
                    .id("library-add-empty")
                    .on_click(cx.listener(|this, _, _, cx| this.add_library_folder(cx))),
            );
        }
        let mut card = settings_card(theme).max_w_full();
        for (i, f) in folders.iter().cloned().enumerate() {
            card = card.child(self.folder_row(theme, i, f, index.as_deref(), cx));
        }
        let root = div().flex().flex_col().gap(px(8.0));
        let mut body = self
            .folder_drop_target(root, theme, cx)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(section_title(theme, "Library folders"))
                    .child(div().flex_1())
                    // LIBR-05 scan menu: changed files, or everything again.
                    .child(
                        btn_ghost(
                            theme,
                            if busy {
                                "Scanning..."
                            } else {
                                "Scan for changes"
                            },
                        )
                        .id("library-scan")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |s, cx| s.scan_library(false, cx))
                        })),
                    )
                    .child(
                        btn_ghost(theme, "Full rescan")
                            .id("library-rescan-all")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.scan_library(true, cx))
                            })),
                    )
                    .child(
                        btn_ghost(theme, "Add folder...")
                            .id("library-add")
                            .on_click(cx.listener(|this, _, _, cx| this.add_library_folder(cx))),
                    ),
            )
            .child(card)
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child("Tip: drop folders onto this page to add them."),
            );
        // MATCH-16: scan progress, or the last scan's summary.
        let (progress, summary, rule_errors) = {
            let l = &self.state.read(cx).lib;
            (l.progress, l.summary.clone(), l.rule_errors.len())
        };
        let status = match (progress, summary) {
            (Some(stage), _) => format!("{}... ({}%)", stage.label(), stage.percent()),
            (None, Some(s)) => {
                let mut t = format!(
                    "{} files: {} recognized, {} not recognized",
                    s.recognized + s.unrecognized,
                    s.recognized,
                    s.unrecognized
                );
                if s.locked > 0 {
                    t.push_str(&format!(", {} locked", s.locked));
                }
                if s.ignored > 0 {
                    t.push_str(&format!(", {} ignored", s.ignored));
                }
                if s.shelved > 0 {
                    t.push_str(&format!(", {} on unavailable drives", s.shelved));
                }
                t.push_str(&format!(
                    " · last scan parsed {} and kept {} in {:.1} s",
                    s.parsed,
                    s.unchanged,
                    s.millis as f64 / 1000.0
                ));
                t
            }
            (None, None) => String::new(),
        };
        if !status.is_empty() {
            body = body.child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(status),
            );
        }
        if rule_errors > 0 {
            body = body.child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.warning)
                    .child(format!(
                        "{rule_errors} matching rule(s) are invalid; see Settings > Matching rules."
                    )),
            );
        }
        body = body.child(self.library_browser(theme, cx));
        let state = self.state.read(cx);
        let Some(index) = state.library.clone() else {
            return body.child(div().text_color(theme.text_muted).child(if busy {
                "Scanning..."
            } else {
                "Not scanned yet."
            }));
        };
        let mut ids: Vec<_> = index.files().iter().map(|f| f.anime_id).collect();
        ids.sort();
        ids.dedup();
        let mut rows: Vec<(String, String, String)> = ids
            .into_iter()
            .map(|id| {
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
                let eps = index.available(id);
                let summary = match (eps.first(), eps.last()) {
                    (Some(a), Some(b)) if eps.len() as u32 == b - a + 1 => {
                        format!("Episodes {}", format_episode_range(*a, *b))
                    }
                    _ => format!("{} episodes", eps.len()),
                };
                let progress = state.row(id).map_or("Not in list".to_string(), |r| {
                    format!("Watched {}", r.entry.progress)
                });
                (title, summary, progress)
            })
            .collect();
        rows.sort_by_key(|r| r.0.to_lowercase());
        body = body
            .child(section_title(theme, "Recognized"))
            .children(rows.into_iter().map(|(title, eps, progress)| {
                div()
                    .flex()
                    .flex_row()
                    .gap(px(12.0))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(hairline(0.05))
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(div().w(px(160.0)).text_color(theme.text_muted).child(eps))
                    .child(
                        div()
                            .w(px(110.0))
                            .text_color(theme.text_faint)
                            .child(progress),
                    )
            }));
        let unmatched = index.unmatched();
        if !unmatched.is_empty() {
            body = body
                .child(section_title(
                    theme,
                    &format!("Not recognized ({})", unmatched.len()),
                ))
                .children(unmatched.iter().take(200).map(|p| {
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_muted)
                        .truncate()
                        .child(p.display().to_string())
                }));
        }
        body
    }
}
