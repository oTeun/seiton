//! Resume positions (#146): where playback of an episode stopped.
//!
//! This is local playback state, not a user edit of the list: AniList has no per-episode
//! position, so these rows bypass `Store::apply_edit` and the sync queue and never leave this
//! computer.

use crate::db::{Store, opt};
use crate::error::Result;
use rusqlite::params;
use seiton_core::AnimeId;

/// A saved playback position, in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EpisodePosition {
    pub episode: u32,
    pub position_secs: f64,
    pub duration_secs: f64,
    /// Size of the file the position came from (0 = unknown).
    pub file_size: u64,
    pub updated_at: i64,
}

impl EpisodePosition {
    /// Share of the episode played, 0..1.
    pub fn fraction(&self) -> f32 {
        if self.duration_secs > 0.0 {
            (self.position_secs / self.duration_secs).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }
}

impl Store {
    pub fn position_get(&self, id: AnimeId, episode: u32) -> Result<Option<EpisodePosition>> {
        self.read(|c| {
            opt(c.query_row(
                "SELECT episode, position_secs, duration_secs, file_size, updated_at FROM episode_position
                 WHERE anime_id = ?1 AND episode = ?2",
                params![id.0, episode],
                |r| {
                    Ok(EpisodePosition {
                        episode: r.get(0)?,
                        position_secs: r.get(1)?,
                        duration_secs: r.get(2)?,
                        file_size: r.get(3)?,
                        updated_at: r.get(4)?,
                    })
                },
            ))
        })
    }

    /// Every saved position. The table holds one row per half-watched episode, so it is read
    /// once at start-up and kept in memory.
    pub fn positions_all(&self) -> Result<Vec<(AnimeId, EpisodePosition)>> {
        self.read(|c| {
            let mut st = c.prepare(
                "SELECT anime_id, episode, position_secs, duration_secs, file_size, updated_at
                 FROM episode_position ORDER BY anime_id, episode",
            )?;
            st.query_map([], |r| {
                Ok((
                    AnimeId(r.get(0)?),
                    EpisodePosition {
                        episode: r.get(1)?,
                        position_secs: r.get(2)?,
                        duration_secs: r.get(3)?,
                        file_size: r.get(4)?,
                        updated_at: r.get(5)?,
                    },
                ))
            })?
            .collect::<rusqlite::Result<_>>()
            .map_err(Into::into)
        })
    }

    pub fn position_put(&self, id: AnimeId, p: &EpisodePosition) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO episode_position(anime_id, episode, position_secs,
                    duration_secs, file_size, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    id.0,
                    p.episode,
                    p.position_secs,
                    p.duration_secs,
                    p.file_size,
                    p.updated_at
                ],
            )?;
            Ok(())
        })
    }

    pub fn position_delete(&self, id: AnimeId, episode: u32) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "DELETE FROM episode_position WHERE anime_id = ?1 AND episode = ?2",
                params![id.0, episode],
            )?;
            Ok(())
        })
    }

    /// Forget every position (the resume setting was turned off).
    pub fn positions_clear(&self) -> Result<()> {
        self.write(|tx| {
            tx.execute("DELETE FROM episode_position", [])?;
            Ok(())
        })
    }
}
