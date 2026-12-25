//! What to watch next (NP-11): the Watching shows as Home's hero and shelf and Now Playing's
//! idle queue (UX.md N6) read them, the queue itself, and the section head both pages use.
//! Generic over the view, because each page is its own entity (#299).

use std::cmp::Reverse;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use seiton_core::{AnimeId, ListGroup};
use seiton_ui::button::icon_button;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::Icon;
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, ink, layout, wash};
use seiton_ui::typography::ui_size;

use super::section_title;
use crate::nav::Page;
use crate::state::{AppState, Row};

/// Continue watching keeps this many shows (NP-11).
const SHELF_LIMIT: usize = 20;
/// How many lines Now Playing's idle queue shows.
const IDLE_QUEUE_LEN: usize = 6;

/// One Continue watching show, read from the store before any element is built.
pub(super) struct Watch {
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
pub(super) fn watch_rows(state: &AppState) -> (Vec<Arc<Row>>, Vec<Watch>) {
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

/// Pick the lead unfinished show (preferring the newest one whose next episode is on disk)
/// and the remaining unfinished shows in order, up to [`IDLE_QUEUE_LEN`] (UX.md N6).
pub(super) fn split_idle_watching(watching: &[Watch]) -> Option<(&Watch, Vec<&Watch>)> {
    let unfinished: Vec<&Watch> = watching.iter().filter(|w| !w.finished()).collect();
    let lead = unfinished
        .iter()
        .copied()
        .find(|w| w.next_on_disk)
        .or_else(|| unfinished.first().copied())?;
    let rest = unfinished
        .into_iter()
        .filter(|w| w.id != lead.id)
        .take(IDLE_QUEUE_LEN)
        .collect();
    Some((lead, rest))
}

/// Now Playing's idle queue: the remaining unfinished shows after the lead card, as a list to
/// pick from. `open` opens an anime page. Home has the poster shelf; this page is about what to
/// start, so episode and file come first.
pub(super) fn idle_queue<V: 'static>(
    state: &Entity<AppState>,
    theme: &Theme,
    rest: &[&Watch],
    open: impl Fn(&mut V, AnimeId, &mut Context<V>) + Copy + 'static,
    cx: &mut Context<V>,
) -> Option<Div> {
    if rest.is_empty() {
        return None;
    }
    let rows: Vec<AnyElement> = rest
        .iter()
        .enumerate()
        .map(|(i, w)| queue_row(state, theme, w, i == 0, open, cx))
        .collect();
    let count = state.read(cx).list_counts[0];
    let link = text_link(theme, "np-all-watching", format!("Watching ({count})")).on_click({
        let state = state.clone();
        move |_, _, cx| {
            state.update(cx, |s, cx| {
                s.navigate(Page::AnimeList(ListGroup::Watching.into()), cx)
            });
        }
    });
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(layout::SPACE_MD))
            .child(section_head(theme, "Up next", Some(link)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(layout::CARD_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface_card)
                    .overflow_hidden()
                    .children(rows),
            ),
    )
}

/// One queue line: poster, title, next episode and progress; Play when the file is here.
fn queue_row<V: 'static>(
    state: &Entity<AppState>,
    theme: &Theme,
    w: &Watch,
    first: bool,
    open: impl Fn(&mut V, AnimeId, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    let id = w.id;
    let cover = state
        .read(cx)
        .row(id)
        .map(|r| r.anime.clone())
        .and_then(|a| crate::posters::poster_for(state, &a, cx));
    let ratio = w
        .total
        .filter(|t| *t > 0)
        .map(|t| (w.progress as f32 / t as f32).clamp(0.0, 1.0));
    let progress = match w.total {
        Some(t) => format!("{} / {t}", w.progress),
        None => format!("{} / ?", w.progress),
    };
    div()
        .id(("np-queue-row", id.0 as usize))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout::SPACE_MD))
        .px(px(layout::SPACE_LG))
        .py(px(layout::SPACE_SM))
        .when(!first, |el| el.border_t_1().border_color(theme.border))
        .cursor_pointer()
        .hover(|s| s.bg(wash(0.04)))
        .on_click(cx.listener(move |this, _, _, cx| open(this, id, cx)))
        .child(poster(
            theme,
            ("np-queue-poster", id.0 as usize),
            cover,
            32.0,
        ))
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
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(w.title.clone()),
                )
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_muted)
                        .child(w.caption()),
                ),
        )
        .child(
            div()
                .flex_none()
                .w(px(120.0))
                .h(px(4.0))
                .rounded_full()
                .bg(ink(0.10))
                .children(ratio.map(|r| {
                    div()
                        .h_full()
                        .w(gpui::relative(r))
                        .rounded_full()
                        .bg(theme.accent_strong)
                })),
        )
        .child(
            div()
                .flex_none()
                .w(px(64.0))
                .flex()
                .justify_end()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .font_features(seiton_ui::typography::tabular())
                .child(progress),
        )
        .child(div().flex_none().w(px(28.0)).when(w.next_on_disk, |el| {
            el.child(
                icon_button(theme, Icon::Play, true)
                    .id(("np-queue-play", id.0 as usize))
                    .size(px(28.0))
                    .tooltip(text_tooltip(format!("Play episode {}", w.next)))
                    .on_click({
                        let state = state.clone();
                        move |_, _, cx| {
                            cx.stop_propagation();
                            state.update(cx, |s, cx| s.play_next(id, cx));
                        }
                    }),
            )
        }))
        .into_any_element()
}

/// Section label with an optional link on the right.
pub(super) fn section_head(theme: &Theme, title: &str, link: Option<gpui::Stateful<Div>>) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn watch(id: u32, progress: u32, total: Option<u32>, next_on_disk: bool) -> Watch {
        Watch {
            id: AnimeId(id),
            title: format!("Show {id}").into(),
            progress,
            total,
            next: progress + 1,
            next_on_disk,
            playing: false,
        }
    }

    #[test]
    fn split_idle_picks_on_disk_lead_without_repeating_or_dropping() {
        let list = vec![
            watch(1, 2, Some(12), false),
            watch(2, 4, Some(12), true),
            watch(3, 12, Some(12), false),
            watch(4, 1, None, true),
        ];
        let (lead, rest) = split_idle_watching(&list).unwrap();
        assert_eq!(lead.id, AnimeId(2));
        let rest_ids: Vec<AnimeId> = rest.into_iter().map(|w| w.id).collect();
        assert_eq!(rest_ids, vec![AnimeId(1), AnimeId(4)]);
    }

    #[test]
    fn split_idle_falls_back_to_first_unfinished_and_skips_finished() {
        let list = vec![
            watch(1, 12, Some(12), false),
            watch(2, 3, Some(12), false),
            watch(3, 5, Some(12), false),
        ];
        let (lead, rest) = split_idle_watching(&list).unwrap();
        assert_eq!(lead.id, AnimeId(2));
        let rest_ids: Vec<AnimeId> = rest.into_iter().map(|w| w.id).collect();
        assert_eq!(rest_ids, vec![AnimeId(3)]);

        assert!(split_idle_watching(&[]).is_none());
        assert!(split_idle_watching(&[watch(1, 12, Some(12), false)]).is_none());
    }
}
