//! Anime List decorations from the library (LIST-11, LIST-12, SET-APP-04), kept out of
//! `list.rs`: the progress bar with "in library" and "aired" segments, the "Play N" pill for
//! anime whose next episode is available, and floating those rows to the top.

use std::sync::Arc;

use gpui::{Div, ParentElement as _, Styled as _, div, px};
use seiton_library::availability::{BarSegments, bar_segments, next_available};
use seiton_ui::theme::{Theme, ink};

use crate::state::{AppState, Row};

/// LIST-12: the row's next episode is in the library (and highlighting is on): the row shows
/// a "Play N" pill.
pub(crate) fn highlight_row(state: &AppState, row: &Row) -> bool {
    state.settings.library.highlight_available && is_next_available(state, row)
}

fn is_next_available(state: &AppState, row: &Row) -> bool {
    state.library.as_ref().is_some_and(|l| {
        next_available(
            &row.entry,
            row.anime.total_episodes(),
            l.episodes(row.anime.id),
        )
    })
}

/// LIST-12 "float on top": rows with the next episode available first (stable otherwise).
pub(crate) fn float_available(state: &AppState, rows: &mut [Arc<Row>]) {
    if state.settings.library.float_available && state.library.is_some() {
        rows.sort_by_key(|r| !is_next_available(state, r));
    }
}

/// LIST-12: the anime mpv is playing right now (recognized).
pub(crate) fn is_playing(state: &AppState, id: seiton_core::AnimeId) -> bool {
    state
        .now
        .recognized
        .as_ref()
        .is_some_and(|r| r.anime_id == id)
}

/// LIST-12: the now-playing mark over a poster's top-left corner (cards on the list and Home).
pub(crate) fn playing_badge(theme: &Theme) -> Div {
    div()
        .absolute()
        .top(px(6.0))
        .left(px(6.0))
        .size(px(22.0))
        .rounded_full()
        .bg(theme.accent_strong)
        .border_1()
        .border_color(ink(0.2))
        .flex()
        .items_center()
        .justify_center()
        .child(
            seiton_ui::icons::icon(seiton_ui::icons::Icon::Play)
                .size(px(11.0))
                .text_color(gpui::white()),
        )
}

/// LIST-11: the progress bar's library and airing segments, `None` for the plain bar. Split
/// from [`library_progress_bar`] so rows can read the state before borrowing `cx` mutably.
pub(crate) fn progress_segments(state: &AppState, row: &Row) -> Option<BarSegments> {
    let lib = &state.settings.library;
    if !lib.progress_available && !lib.progress_aired {
        return None;
    }
    let available = if lib.progress_available {
        state
            .library
            .as_ref()
            .map_or(&[][..], |l| l.episodes(row.anime.id))
    } else {
        &[]
    };
    let aired =
        if lib.progress_aired && row.anime.status != Some(seiton_core::AiringStatus::Finished) {
            let jst = seiton_core::date::jst_today(AppState::now());
            let released = state.torrent.released.get(&row.anime.id).copied();
            row.anime.last_aired_episode_hinted(&jst, released)
        } else {
            0
        };
    Some(bar_segments(
        row.entry.progress,
        row.anime.total_episodes(),
        aired,
        available,
    ))
}

/// LIST-11: progress bar with library and airing segments.
pub(crate) fn library_progress_bar(
    theme: &Theme,
    segments: Option<&BarSegments>,
    row: &Row,
) -> Div {
    let Some(s) = segments else {
        return super::progress_bar(theme, row.entry.progress, row.anime.total_episodes());
    };
    // Same legend as the anime page's episode strip: filled = watched, outlined = in the
    // library, grey = aired.
    let mut bar = div()
        .flex_1()
        .h(px(5.0))
        .rounded_full()
        .bg(ink(0.06))
        .relative()
        .overflow_hidden();
    if s.aired > 0.0 {
        bar = bar.child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .h_full()
                .w(gpui::relative(s.aired))
                .bg(ink(0.10)),
        );
    }
    for &(a, b) in &s.available {
        bar = bar.child(
            div()
                .absolute()
                .top_0()
                .h_full()
                .left(gpui::relative(a))
                .w(gpui::relative(b - a))
                .rounded(px(1.0))
                .border_1()
                .border_color(theme.accent.opacity(0.45)),
        );
    }
    bar.child(
        div()
            .absolute()
            .top_0()
            .left_0()
            .h_full()
            .w(gpui::relative(s.watched))
            .rounded_full()
            .bg(theme.accent),
    )
}
