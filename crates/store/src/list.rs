//! List entries, `apply_edit` (local-first edit pipeline) and server merge (SYNC-04).

use crate::db::{Store, opt};
use crate::error::Result;
use crate::history::{self, HistoryKind};
use crate::queue::{self, QueueAction};
use rusqlite::{Connection, Row, params};
use seiton_core::{AnimeId, DirtyFields, EntryId, EntryPatch, FuzzyDate, ListEntry, ListStatus};

const COLS: &str = "anime_id, remote_id, status, progress, score, repeat, started_year, \
    started_month, started_day, completed_year, completed_month, completed_day, notes, private, \
    updated_at, pending_delete";

fn from_row(r: &Row<'_>) -> rusqlite::Result<ListEntry> {
    let status: String = r.get(2)?;
    let status = ListStatus::from_anilist(&status).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            2,
            rusqlite::types::Type::Text,
            format!("status {status}").into(),
        )
    })?;
    Ok(ListEntry {
        anime_id: AnimeId(r.get(0)?),
        remote_id: r.get::<_, Option<u64>>(1)?.map(EntryId),
        status,
        progress: r.get(3)?,
        score: r.get(4)?,
        repeat: r.get(5)?,
        started_at: FuzzyDate::new(r.get(6)?, r.get(7)?, r.get(8)?),
        completed_at: FuzzyDate::new(r.get(9)?, r.get(10)?, r.get(11)?),
        notes: r.get(12)?,
        private: r.get::<_, i64>(13)? != 0,
        updated_at: r.get(14)?,
        pending_delete: r.get::<_, i64>(15)? != 0,
    })
}

pub(crate) fn get_entry(conn: &Connection, id: AnimeId) -> Result<Option<ListEntry>> {
    opt(conn.query_row(
        &format!("SELECT {COLS} FROM list_entry WHERE anime_id = ?1"),
        [id.0],
        from_row,
    ))
}

pub(crate) fn save_entry(conn: &Connection, e: &ListEntry) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT OR REPLACE INTO list_entry({COLS})
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)"
        ),
        params![
            e.anime_id.0,
            e.remote_id.map(|r| r.0),
            e.status.as_str(),
            e.progress,
            e.score,
            e.repeat,
            e.started_at.year,
            e.started_at.month,
            e.started_at.day,
            e.completed_at.year,
            e.completed_at.month,
            e.completed_at.day,
            e.notes,
            e.private,
            e.updated_at,
            e.pending_delete,
        ],
    )?;
    Ok(())
}

pub(crate) fn delete_entry(conn: &Connection, id: AnimeId) -> Result<()> {
    conn.execute("DELETE FROM list_entry WHERE anime_id = ?1", [id.0])?;
    Ok(())
}

/// What `apply_edit` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditOutcome {
    /// Fields that changed by this edit (empty for a no-op or a removal).
    pub patch: EntryPatch,
    pub dirty: DirtyFields,
    /// Queue action now pending for the anime (`None` if the queue row vanished/no-op).
    pub action: Option<QueueAction>,
    /// The edit collapsed an unsent add (add then delete): nothing left to sync.
    pub collapsed: bool,
    /// Entry as stored (`None` after a hard removal).
    pub entry: Option<ListEntry>,
    pub history_id: Option<i64>,
}

impl EditOutcome {
    fn noop(action: Option<QueueAction>, entry: Option<ListEntry>) -> Self {
        EditOutcome {
            patch: EntryPatch::default(),
            dirty: DirtyFields::empty(),
            action,
            collapsed: false,
            entry,
            history_id: None,
        }
    }
}

/// Counts from [`Store::replace_list_from_server`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServerMergeStats {
    pub upserted: usize,
    /// Kept local because a queue item is pending for the anime.
    pub kept_local: usize,
    pub pruned: usize,
    /// Queue items dropped in favour of the server's entry: stuck ones (changes AniList
    /// rejected for good, #55) and adds the server is further with (#429).
    pub reverted: usize,
}

impl Store {
    pub fn get_entry(&self, id: AnimeId) -> Result<Option<ListEntry>> {
        self.read(|c| get_entry(c, id))
    }

    /// All entries including ones pending removal (check `pending_delete`).
    pub fn list_entries(&self) -> Result<Vec<ListEntry>> {
        self.read(|c| {
            let mut st = c.prepare(&format!("SELECT {COLS} FROM list_entry ORDER BY anime_id"))?;
            let rows = st.query_map([], from_row)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn list_entries_by_status(&self, status: ListStatus) -> Result<Vec<ListEntry>> {
        self.read(|c| {
            let mut st = c.prepare(&format!(
                "SELECT {COLS} FROM list_entry WHERE status = ?1 AND pending_delete = 0
                 ORDER BY anime_id"
            ))?;
            let rows = st.query_map([status.as_str()], from_row)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Apply a local edit: update the entry, append history, merge into the queue. A
    /// `new_entry` with `pending_delete = true` requests removal. `now` is unix seconds.
    pub fn apply_edit(
        &self,
        anime_id: AnimeId,
        new_entry: &ListEntry,
        now: i64,
    ) -> Result<EditOutcome> {
        self.write(|tx| {
            if new_entry.pending_delete {
                apply_delete(tx, anime_id, now)
            } else {
                apply_update(tx, anime_id, new_entry, now)
            }
        })
    }

    /// Replace the local list with the server's (SYNC-04). Anime with a pending queue item
    /// keep their local values, except an *add* of an anime that is further on the server
    /// already (#429); entries the server lacks are pruned unless queued. Stuck
    /// items (rejected by AniList for good, #55) are dropped first: AniList wins, so those
    /// entries get the server's version, or are removed when the server lacks them.
    pub fn replace_list_from_server(&self, server: &[ListEntry]) -> Result<ServerMergeStats> {
        self.write(|tx| {
            let reverted = queue::remove_stuck(tx)?;
            let mut queued = queue::queued_ids(tx)?;
            let mut stats = ServerMergeStats {
                reverted,
                ..Default::default()
            };
            let mut seen = std::collections::HashSet::new();
            for s in server {
                seen.insert(s.anime_id.0);
                if let Some(q) = queue::get_by_anime(tx, s.anime_id)?
                    && q.action == QueueAction::Add
                    && !q.in_flight
                    && get_entry(tx, s.anime_id)?.is_some_and(|local| further(s, &local))
                {
                    queue::remove(tx, q.id)?;
                    queued.remove(&s.anime_id.0);
                    stats.reverted += 1;
                }
                if queued.contains(&s.anime_id.0) {
                    stats.kept_local += 1;
                    if let Some(mut local) = get_entry(tx, s.anime_id)?
                        && local.remote_id.is_none()
                        && s.remote_id.is_some()
                    {
                        local.remote_id = s.remote_id;
                        save_entry(tx, &local)?;
                    }
                    continue;
                }
                let mut e = s.clone();
                e.pending_delete = false;
                save_entry(tx, &e)?;
                stats.upserted += 1;
            }
            let mut st = tx.prepare("SELECT anime_id FROM list_entry")?;
            let ids: Vec<u32> = st
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            drop(st);
            for id in ids {
                if !seen.contains(&id) && !queued.contains(&id) {
                    delete_entry(tx, AnimeId(id))?;
                    stats.pruned += 1;
                }
            }
            Ok(stats)
        })
    }

    /// Server said the anime does not exist (404): drop its cache and entry unless queued
    /// (SYNC-06). Returns whether anything was removed.
    pub fn invalidate_anime(&self, id: AnimeId) -> Result<bool> {
        self.write_metadata(|tx| {
            if queue::get_by_anime(tx, id)?.is_some() {
                return Ok(false);
            }
            let a = tx.execute("DELETE FROM anime WHERE id = ?1", [id.0])?;
            let b = tx.execute("DELETE FROM list_entry WHERE anime_id = ?1", [id.0])?;
            Ok(a + b > 0)
        })
    }

    /// Forget every AniList entry id (#243): the local list belongs to another account, whose
    /// entry ids must never be sent with this account's token. Saves then go by media id and
    /// the next pull fills in the new account's ids. Returns how many entries had one.
    pub fn clear_remote_ids(&self) -> Result<usize> {
        self.write(|tx| {
            Ok(tx.execute(
                "UPDATE list_entry SET remote_id = NULL WHERE remote_id IS NOT NULL",
                [],
            )?)
        })
    }
}

/// Whether `a` has seen more of the anime than `b`: finished it (once), else more episodes.
fn further(a: &ListEntry, b: &ListEntry) -> bool {
    let seen = |e: &ListEntry| {
        let finished =
            e.repeat > 0 || matches!(e.status, ListStatus::Completed | ListStatus::Repeating);
        (finished, e.progress)
    };
    seen(a) > seen(b)
}

fn apply_update(
    tx: &Connection,
    anime_id: AnimeId,
    new: &ListEntry,
    now: i64,
) -> Result<EditOutcome> {
    let old = get_entry(tx, anime_id)?;
    let in_list = old.as_ref().filter(|e| !e.pending_delete);
    let revive = old.is_some() && in_list.is_none();
    let patch = if revive {
        EntryPatch::from_entry(new, DirtyFields::all())
    } else {
        EntryPatch::from_diff(in_list, new)
    };
    let existing = queue::get_by_anime(tx, anime_id)?;
    if patch.is_empty() {
        return Ok(EditOutcome::noop(existing.map(|q| q.action), old));
    }

    let mut stored = new.clone();
    stored.anime_id = anime_id;
    stored.updated_at = now;
    stored.pending_delete = false;
    stored.remote_id = old.as_ref().and_then(|o| o.remote_id).or(new.remote_id);

    let action = match existing {
        None => {
            let action = if in_list.is_some() || stored.remote_id.is_some() {
                QueueAction::Update
            } else {
                QueueAction::Add
            };
            let base = in_list.map_or(0, |e| e.progress);
            queue::insert(tx, anime_id, action, &patch, base, now)?;
            action
        }
        Some(item) if item.action == QueueAction::Delete => {
            // Removal not yet sent is superseded by the re-add.
            let full = EntryPatch::from_entry(&stored, DirtyFields::all());
            let action = if item.in_flight {
                stored.remote_id = None;
                QueueAction::Add
            } else {
                QueueAction::Update
            };
            queue::rewrite(tx, item.id, action, &full, now)?;
            if action == QueueAction::Add {
                // The in-flight removal takes the entry off AniList: nothing is synced.
                queue::set_base_progress(tx, item.id, 0)?;
            }
            action
        }
        Some(item) => {
            let mut merged = item.patch.clone();
            merged.merge(&patch);
            queue::rewrite(tx, item.id, item.action, &merged, now)?;
            item.action
        }
    };
    save_entry(tx, &stored)?;
    let kind = if in_list.is_none() {
        HistoryKind::Add
    } else {
        HistoryKind::Update
    };
    let hid = history::append(tx, anime_id, now, kind, &patch)?;
    let dirty = patch.dirty();
    Ok(EditOutcome {
        patch,
        dirty,
        action: Some(action),
        collapsed: false,
        entry: Some(stored),
        history_id: Some(hid),
    })
}

fn apply_delete(tx: &Connection, anime_id: AnimeId, now: i64) -> Result<EditOutcome> {
    let Some(mut old) = get_entry(tx, anime_id)? else {
        return Ok(EditOutcome::noop(None, None));
    };
    let existing = queue::get_by_anime(tx, anime_id)?;
    if old.pending_delete {
        return Ok(EditOutcome::noop(Some(QueueAction::Delete), Some(old)));
    }
    let hid = history::append(
        tx,
        anime_id,
        now,
        HistoryKind::Remove,
        &EntryPatch::default(),
    )?;

    let never_sent = match &existing {
        Some(q) => q.action == QueueAction::Add && !q.in_flight,
        None => old.remote_id.is_none(),
    };
    if never_sent {
        // add then delete collapses: nothing ever reached the server.
        if let Some(q) = existing {
            queue::remove(tx, q.id)?;
        }
        delete_entry(tx, anime_id)?;
        return Ok(EditOutcome {
            patch: EntryPatch::default(),
            dirty: DirtyFields::empty(),
            action: None,
            collapsed: true,
            entry: None,
            history_id: Some(hid),
        });
    }

    let empty = EntryPatch::default();
    match existing {
        Some(q) => queue::rewrite(tx, q.id, QueueAction::Delete, &empty, now)?,
        None => queue::insert(tx, anime_id, QueueAction::Delete, &empty, old.progress, now)?,
    }
    old.pending_delete = true;
    old.updated_at = now;
    save_entry(tx, &old)?;
    Ok(EditOutcome {
        patch: empty,
        dirty: DirtyFields::empty(),
        action: Some(QueueAction::Delete),
        collapsed: false,
        entry: Some(old),
        history_id: Some(hid),
    })
}
