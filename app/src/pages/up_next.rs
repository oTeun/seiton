//! What to watch next (NP-11): the Watching shows as Home's hero and shelf read them, and the
//! section head helper.

use std::cmp::Reverse;
use std::sync::Arc;

use gpui::{
    Div, InteractiveElement as _, ParentElement as _, SharedString, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use seiton_core::{AnimeId, ListGroup};
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use super::section_title;
use crate::state::{AppState, Row};

/// Continue watching keeps this many shows (NP-11).
const SHELF_LIMIT: usize = 20;

/// One Continue watching show, read from the store before any element is built.
pub(crate) struct Watch {
    pub id: AnimeId,
    pub title: SharedString,
    pub progress: u32,
    pub total: Option<u32>,
    /// The episode Play would start.
    pub next: u32,
    /// The next episode's file is in the library (LIBR-05).
    pub next_on_disk: bool,
    pub playing: bool,
}

impl Watch {
    pub fn finished(&self) -> bool {
        self.total.is_some_and(|t| self.progress >= t)
    }

    /// Share watched, for the progress bars; none when the total is unknown.
    pub fn ratio(&self) -> Option<f32> {
        self.total
            .filter(|t| *t > 0)
            .map(|t| (self.progress as f32 / t as f32).min(1.0))
    }

    /// What comes next; the cover already shows watched / total (UX.md D4).
    pub fn caption(&self) -> String {
        match () {
            _ if self.finished() => "All watched".to_string(),
            _ if self.next_on_disk => format!("Ep {} \u{b7} on disk", self.next),
            _ => format!("Ep {}", self.next),
        }
    }
}

/// The Watching rows, newest first, with what the shelves show for each.
pub(crate) fn watch_rows(state: &AppState) -> (Vec<Arc<Row>>, Vec<Watch>) {
    let mut rows: Vec<Arc<Row>> = state.rows_in(ListGroup::Watching).cloned().collect();
    rows.sort_by_key(|r| Reverse(r.entry.updated_at));
    let watching = rows
        .iter()
        .take(SHELF_LIMIT)
        .map(|r| {
            let id = r.anime.id;
            let total = r.anime.total_episodes();
            let next = seiton_library::next_episode_number(Some(&r.entry), total);
            let finished = total.is_some_and(|t| r.entry.progress >= t);
            Watch {
                id,
                title: r.title.clone(),
                progress: r.entry.progress,
                total,
                next,
                next_on_disk: !finished && state.available_episodes(id).contains(&next),
                playing: super::list_library::is_playing(state, id),
            }
        })
        .collect();
    (rows, watching)
}

/// Section label with an optional link on the right.
pub(super) fn section_head(theme: &Theme, title: &str, link: Option<gpui::Stateful<Div>>) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(layout::SPACE_MD))
        .child(section_title(theme, title))
        .when_some(link, |el, link| el.child(link))
}

/// Accent text link, as on the anime page.
pub(super) fn text_link(theme: &Theme, id: &'static str, label: String) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.accent)
        .cursor_pointer()
        .hover(|s| s.opacity(0.8))
        .child(label)
}
