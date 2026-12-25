//! Anime List decorations from the library (LIST-11, LIST-12): the progress
//! bar's "in library" and "aired" segments and whether the next episode is available. The
//! shared card and row draw them (`cards.rs`).

use seiton_library::availability::{BarSegments, bar_segments, next_available};

use crate::state::{AppState, Row};

/// LIST-12: the row's next episode is in the library: the row shows a "Play N" pill.
pub(crate) fn is_next_available(state: &AppState, row: &Row) -> bool {
    state.library().is_some_and(|l| {
        next_available(
            &row.entry,
            row.anime.total_episodes(),
            l.episodes(row.anime.id),
        )
    })
}

/// How long a newly arrived episode counts as new (UX.md D3).
const NEW_FOR_SECS: i64 = 7 * 24 * 3600;

/// The card's "New" badge: the next episode is on disk and arrived in the last week, so the
/// badge marks a change instead of every anime with files.
pub(crate) fn is_next_new(state: &AppState, row: &Row) -> bool {
    if !is_next_available(state, row) {
        return false;
    }
    let next = row.entry.progress + 1;
    state.library().is_some_and(|l| {
        l.arrived_at(row.anime.id, next)
            .is_some_and(|at| AppState::now() - at < NEW_FOR_SECS)
    })
}

/// LIST-12: the anime mpv is playing right now (recognized).
pub(crate) fn is_playing(state: &AppState, id: seiton_core::AnimeId) -> bool {
    state.now.playing().is_some_and(|r| r.anime_id == id)
}

/// LIST-11: the progress bar's library and airing segments. Read before `cx` is borrowed
/// mutably.
pub(crate) fn progress_segments(state: &AppState, row: &Row) -> BarSegments {
    let available = state
        .library()
        .map_or(&[][..], |l| l.episodes(row.anime.id));
    let aired = if row.anime.status != Some(seiton_core::AiringStatus::Finished) {
        let jst = seiton_core::date::jst_today(AppState::now());
        let released = state.torrent.released.get(&row.anime.id).copied();
        row.anime.last_aired_episode_hinted(&jst, released)
    } else {
        0
    };
    bar_segments(
        row.entry.progress,
        row.anime.total_episodes(),
        aired,
        available,
    )
}
