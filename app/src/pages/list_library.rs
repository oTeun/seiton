//! Anime List decorations from the library (LIST-11, LIST-12, SET-APP-04), kept out of
//! `list.rs`: the progress bar with "in library" and "aired" segments, the row highlight for
//! anime whose next episode is available, and floating those rows to the top.

use std::sync::Arc;

use gpui::{Div, ParentElement as _, Styled as _, div, px};
use seiton_library::availability::{bar_segments, next_available};
use seiton_ui::theme::{Theme, ink};

use crate::state::{AppState, Row};

/// LIST-12: the row's next episode is in the library (and highlighting is on).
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

/// Background of a highlighted row.
pub(crate) fn highlight_bg(theme: &Theme) -> gpui::Hsla {
    theme.accent_wash
}

/// LIST-11: progress bar with library and airing segments.
pub(crate) fn library_progress_bar(theme: &Theme, state: &AppState, row: &Row) -> Div {
    let lib = &state.settings.library;
    if !lib.progress_available && !lib.progress_aired {
        return super::progress_bar(theme, row.entry.progress, row.anime.total_episodes());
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
            row.anime.last_aired_episode(&jst)
        } else {
            0
        };
    let s = bar_segments(
        row.entry.progress,
        row.anime.total_episodes(),
        aired,
        available,
    );
    let mut bar = div()
        .flex_1()
        .h(px(4.0))
        .rounded_full()
        .bg(ink(0.08))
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
                .bg(ink(0.12)),
        );
    }
    for (a, b) in s.available {
        bar = bar.child(
            div()
                .absolute()
                .top_0()
                .h_full()
                .left(gpui::relative(a))
                .w(gpui::relative(b - a))
                .bg(theme.accent.opacity(0.45)),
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
            .bg(theme.accent_strong),
    )
}
