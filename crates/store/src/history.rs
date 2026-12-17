//! Taiga-style history log (HIST-*).

use crate::db::Store;
use crate::error::Result;
use rusqlite::{Connection, Row, params};
use seiton_core::{AnimeId, EntryPatch};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryKind {
    Add,
    Update,
    Remove,
}

impl HistoryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            HistoryKind::Add => "add",
            HistoryKind::Update => "update",
            HistoryKind::Remove => "remove",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "add" => HistoryKind::Add,
            "remove" => HistoryKind::Remove,
            _ => HistoryKind::Update,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryRow {
    pub id: i64,
    pub anime_id: AnimeId,
    /// Unix seconds.
    pub time: i64,
    pub kind: HistoryKind,
    /// Progress after the edit, when it changed.
    pub episode: Option<u32>,
    /// The fields that changed.
    pub details: EntryPatch,
}

fn from_row(r: &Row<'_>) -> rusqlite::Result<HistoryRow> {
    let details: String = r.get(5)?;
    Ok(HistoryRow {
        id: r.get(0)?,
        anime_id: AnimeId(r.get(1)?),
        time: r.get(2)?,
        kind: HistoryKind::parse(&r.get::<_, String>(3)?),
        episode: r.get(4)?,
        details: serde_json::from_str(&details).unwrap_or_default(),
    })
}

pub(crate) fn append(
    conn: &Connection,
    anime_id: AnimeId,
    time: i64,
    kind: HistoryKind,
    patch: &EntryPatch,
) -> Result<i64> {
    conn.execute(
        "INSERT INTO history(anime_id, time, kind, episode, details) VALUES (?1,?2,?3,?4,?5)",
        params![
            anime_id.0,
            time,
            kind.as_str(),
            patch.progress,
            serde_json::to_string(patch)?
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

impl Store {
    /// Newest first.
    pub fn history_list(&self, limit: usize) -> Result<Vec<HistoryRow>> {
        self.read(|c| {
            let mut st = c.prepare(
                "SELECT id, anime_id, time, kind, episode, details FROM history
                 ORDER BY time DESC, id DESC LIMIT ?1",
            )?;
            let rows = st.query_map([limit as i64], from_row)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// HIST-02: delete rows by id in one transaction, so a merged run goes whole or not at all.
    /// Returns the rows deleted.
    pub fn history_remove(&self, ids: &[i64]) -> Result<usize> {
        self.write(|tx| {
            let mut st = tx.prepare("DELETE FROM history WHERE id = ?1")?;
            let mut deleted = 0;
            for id in ids {
                deleted += st.execute([id])?;
            }
            Ok(deleted)
        })
    }

    pub fn history_clear(&self) -> Result<usize> {
        self.write(|tx| Ok(tx.execute("DELETE FROM history", [])?))
    }

    /// HIST-04: keep only the newest `keep` rows (0 keeps everything). Returns rows deleted.
    pub fn history_trim(&self, keep: usize) -> Result<usize> {
        if keep == 0 {
            return Ok(0);
        }
        // Runs after every edit: no write transaction while there is nothing to trim (#247).
        let over = self.read(|c| {
            let sql = "SELECT EXISTS(SELECT 1 FROM history LIMIT 1 OFFSET ?1)";
            Ok(c.query_row(sql, [keep as i64], |r| r.get::<_, bool>(0))?)
        })?;
        if !over {
            return Ok(0);
        }
        self.write(|tx| {
            Ok(tx.execute(
                "DELETE FROM history WHERE id NOT IN (
                     SELECT id FROM history ORDER BY time DESC, id DESC LIMIT ?1)",
                [keep as i64],
            )?)
        })
    }

    /// Insert a history row as-is (imports, SHELL-14). Returns its id.
    pub fn history_insert(
        &self,
        anime_id: AnimeId,
        time: i64,
        kind: HistoryKind,
        patch: &EntryPatch,
    ) -> Result<i64> {
        self.write(|tx| append(tx, anime_id, time, kind, patch))
    }

    /// Anime ids most recently watched first (play-next helpers).
    pub fn history_recent_anime(&self, limit: usize) -> Result<Vec<AnimeId>> {
        self.read(|c| {
            let mut st = c.prepare(
                "SELECT anime_id FROM history WHERE episode IS NOT NULL
                 GROUP BY anime_id ORDER BY MAX(time) DESC, MAX(id) DESC LIMIT ?1",
            )?;
            let rows = st.query_map([limit as i64], |r| Ok(AnimeId(r.get(0)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }
}
