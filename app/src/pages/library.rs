//! Library page: folders and what the episode index recognized (the full file browser,
//! LIBR-08, is LATER).

use gpui::{
    Context, Div, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, px,
};
use seiton_core::format::format_episode_range;
use seiton_ui::button::btn_ghost;
use seiton_ui::icons::Icon;
use seiton_ui::theme::{Theme, hairline, layout};
use seiton_ui::typography::ui_size;

use super::{empty_state, section_title};
use crate::shell::Shell;

impl Shell {
    pub(crate) fn library_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let state = self.state.read(cx);
        let folders = state.settings.library.folders.clone();
        if folders.is_empty() {
            return div().child(empty_state(
                theme,
                Icon::Folder,
                "No library folders",
                "Add a folder in Settings and Seiton will match episodes to your list.",
            ));
        }
        let busy = state.library_busy;
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(section_title(theme, "Library folders"))
                    .child(div().flex_1())
                    .child(
                        btn_ghost(theme, if busy { "Scanning..." } else { "Scan now" })
                            .id("library-scan")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.rebuild_library(cx))
                            })),
                    ),
            )
            .children(folders.iter().map(|f| {
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(if f.exists() {
                        theme.text_muted
                    } else {
                        theme.warning
                    })
                    .child(f.display().to_string())
            }));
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
