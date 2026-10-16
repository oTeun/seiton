//! Persistent offline update queue (Taiga semantics): one row per anime, dirty-field mask plus
//! merged values, oldest first, retry bookkeeping, in-flight reconciliation.

use crate::db::{Store, opt};
use crate::error::{Result, StoreError};
use crate::list;
use rusqlite::{Connection, Row, params};
use seiton_core::edit::merge_server_entry;
use seiton_core::{AnimeId, DirtyFields, EntryPatch, ListEntry};

/// Wait for edits made in a row to settle before sending (Taiga: 10 s).
pub const SETTLE_SECS: i64 = 10;
/// Retry delay after a failed request (Taiga: 5 min).
pub const RETRY_SECS: i64 = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueAction {
    Add,
    Update,
    Delete,
}

impl QueueAction {
    pub fn as_str(self) -> &'static str {
        match self {
            QueueAction::Add => "add",
            QueueAction::Update => "update",
            QueueAction::Delete => "delete",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "add" => Some(QueueAction::Add),
            "update" => Some(QueueAction::Update),
            "delete" => Some(QueueAction::Delete),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueItem {
    pub id: i64,
    pub anime_id: AnimeId,
    pub action: QueueAction,
    pub dirty: DirtyFields,
    pub patch: EntryPatch,
    pub created_at: i64,
    pub updated_at: i64,
    pub attempts: u32,
    pub last_error: Option<String>,
    pub next_attempt_at: i64,
    pub in_flight: bool,
    /// Action that was in flight when `mark_in_flight` ran.
    pub in_flight_action: Option<QueueAction>,
    /// Progress AniList last confirmed (`None` for rows from before it was recorded).
    pub base_progress: Option<u32>,
    /// AniList rejected the change for good (#55): not retried automatically, and the next
    /// list pull replaces the entry with AniList's version and drops the item.
    pub failed_permanently: bool,
}

impl QueueItem {
    /// Episodes whose watched state is not on AniList yet: between the confirmed and the
    /// queued progress. `None` when progress is not part of the pending change.
    pub fn pending_episodes(&self) -> Option<std::ops::RangeInclusive<u32>> {
        let to = self.patch.progress?;
        let from = self.base_progress.unwrap_or(to.saturating_sub(1));
        let (lo, hi) = if from <= to { (from, to) } else { (to, from) };
        (hi > lo).then(|| lo + 1..=hi)
    }
}

/// Result of [`Store::queue_complete_with_entry`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompleteOutcome {
    /// Fields edited while the request was in flight; they stay queued.
    pub remaining: DirtyFields,
    /// The queue row is gone.
    pub removed: bool,
}

const COLS: &str = "id, anime_id, action, dirty, patch, created_at, updated_at, attempts, \
                    last_error, next_attempt_at, in_flight, in_flight_action, base_progress, \
                    failed_permanently";

fn from_row(r: &Row<'_>) -> rusqlite::Result<QueueItem> {
    let bad = |e: String| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, e.into())
    };
    let action: String = r.get(2)?;
    let patch: String = r.get(4)?;
    let ifa: Option<String> = r.get(11)?;
    Ok(QueueItem {
        id: r.get(0)?,
        anime_id: AnimeId(r.get(1)?),
        action: QueueAction::parse(&action).ok_or_else(|| bad(format!("action {action}")))?,
        dirty: DirtyFields::from_bits_truncate(r.get::<_, u16>(3)?),
        patch: serde_json::from_str(&patch).map_err(|e| bad(e.to_string()))?,
        created_at: r.get(5)?,
        updated_at: r.get(6)?,
        attempts: r.get(7)?,
        last_error: r.get(8)?,
        next_attempt_at: r.get(9)?,
        in_flight: r.get::<_, i64>(10)? != 0,
        in_flight_action: ifa.as_deref().and_then(QueueAction::parse),
        base_progress: r.get(12)?,
        failed_permanently: r.get::<_, i64>(13)? != 0,
    })
}

pub(crate) fn get_by_anime(conn: &Connection, anime_id: AnimeId) -> Result<Option<QueueItem>> {
    opt(conn.query_row(
        &format!("SELECT {COLS} FROM update_queue WHERE anime_id = ?1"),
        [anime_id.0],
        from_row,
    ))
}

pub(crate) fn get(conn: &Connection, id: i64) -> Result<Option<QueueItem>> {
    opt(conn.query_row(
        &format!("SELECT {COLS} FROM update_queue WHERE id = ?1"),
        [id],
        from_row,
    ))
}

/// Queue a change; `base_progress` is the progress AniList has before it.
pub(crate) fn insert(
    conn: &Connection,
    anime_id: AnimeId,
    action: QueueAction,
    patch: &EntryPatch,
    base_progress: u32,
    now: i64,
) -> Result<()> {
    conn.execute(
        "INSERT INTO update_queue(anime_id, action, dirty, patch, created_at, updated_at,
                                  next_attempt_at, base_progress)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7)",
        params![
            anime_id.0,
            action.as_str(),
            patch.dirty().bits(),
            serde_json::to_string(patch)?,
            now,
            now + SETTLE_SECS,
            base_progress
        ],
    )?;
    Ok(())
}

pub(crate) fn set_base_progress(conn: &Connection, id: i64, progress: u32) -> Result<()> {
    conn.execute(
        "UPDATE update_queue SET base_progress = ?2 WHERE id = ?1",
        params![id, progress],
    )?;
    Ok(())
}

/// Rewrite action/patch of an existing row after a local edit (re-settles the timer). A new
/// edit is worth sending again, so a stuck item (#55) becomes retryable.
pub(crate) fn rewrite(
    conn: &Connection,
    id: i64,
    action: QueueAction,
    patch: &EntryPatch,
    now: i64,
) -> Result<()> {
    conn.execute(
        "UPDATE update_queue SET action = ?2, dirty = ?3, patch = ?4, updated_at = ?5,
                next_attempt_at = ?6, failed_permanently = 0 WHERE id = ?1",
        params![
            id,
            action.as_str(),
            patch.dirty().bits(),
            serde_json::to_string(patch)?,
            now,
            now + SETTLE_SECS
        ],
    )?;
    Ok(())
}

pub(crate) fn remove(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("DELETE FROM update_queue WHERE id = ?1", [id])?;
    Ok(())
}

pub(crate) fn queued_ids(conn: &Connection) -> Result<std::collections::HashSet<u32>> {
    let mut st = conn.prepare("SELECT anime_id FROM update_queue")?;
    let rows = st.query_map([], |r| r.get::<_, u32>(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Drop the items AniList rejected for good (#55). Returns how many were dropped.
pub(crate) fn remove_stuck(conn: &Connection) -> Result<usize> {
    Ok(conn.execute(
        "DELETE FROM update_queue WHERE failed_permanently = 1 AND in_flight = 0",
        [],
    )?)
}

/// Fields of `current` whose queued value differs from what was sent (i.e. re-edited).
fn changed_since(current: &EntryPatch, sent: &EntryPatch) -> DirtyFields {
    let mut keep = DirtyFields::empty();
    macro_rules! chk {
        ($f:ident, $flag:ident) => {
            if current.$f.is_some() && current.$f != sent.$f {
                keep |= DirtyFields::$flag;
            }
        };
    }
    chk!(progress, PROGRESS);
    chk!(score, SCORE);
    chk!(status, STATUS);
    chk!(repeat, REPEAT);
    chk!(started_at, STARTED);
    chk!(completed_at, COMPLETED);
    chk!(notes, NOTES);
    chk!(private, PRIVATE);
    keep
}

impl Store {
    /// Oldest item that is settled, not in flight, not stuck, and past its retry time.
    pub fn queue_next_due(&self, now: i64) -> Result<Option<QueueItem>> {
        self.read(|c| {
            opt(c.query_row(
                &format!(
                    "SELECT {COLS} FROM update_queue
                     WHERE in_flight = 0 AND failed_permanently = 0 AND next_attempt_at <= ?1
                     ORDER BY created_at, id LIMIT 1"
                ),
                [now],
                from_row,
            ))
        })
    }

    pub fn queue_list(&self) -> Result<Vec<QueueItem>> {
        self.read(|c| {
            let mut st = c.prepare(&format!(
                "SELECT {COLS} FROM update_queue ORDER BY created_at, id"
            ))?;
            let rows = st.query_map([], from_row)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn queue_len(&self) -> Result<usize> {
        self.read(|c| Ok(c.query_row("SELECT COUNT(*) FROM update_queue", [], |r| r.get(0))?))
    }

    /// Items that still hold back a list pull (push before pull): every item except the
    /// stuck ones AniList rejected for good (#55).
    pub fn queue_len_unsent(&self) -> Result<usize> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM update_queue WHERE failed_permanently = 0",
                [],
                |r| r.get(0),
            )?)
        })
    }

    pub fn queue_item(&self, anime_id: AnimeId) -> Result<Option<QueueItem>> {
        self.read(|c| get_by_anime(c, anime_id))
    }

    /// Flag the item as being sent and return the snapshot to send. The caller passes the
    /// patch it actually sent back to `queue_complete`.
    pub fn queue_mark_in_flight(&self, id: i64) -> Result<QueueItem> {
        self.write(|tx| {
            let item = get(tx, id)?.ok_or_else(|| StoreError::NotFound(format!("queue {id}")))?;
            tx.execute(
                "UPDATE update_queue SET in_flight = 1, in_flight_action = ?2 WHERE id = ?1",
                params![id, item.action.as_str()],
            )?;
            Ok(QueueItem {
                in_flight: true,
                in_flight_action: Some(item.action),
                ..item
            })
        })
    }

    /// Clear in-flight flags (startup crash recovery).
    pub fn reset_in_flight(&self) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "UPDATE update_queue SET in_flight = 0, in_flight_action = NULL WHERE in_flight = 1",
                [],
            )?;
            Ok(())
        })
    }

    /// Success without a server entry to fold back.
    pub fn queue_complete(&self, id: i64, sent: &EntryPatch) -> Result<CompleteOutcome> {
        self.queue_complete_with_entry(id, sent, None)
    }

    /// Success. Only fields not re-edited since `sent` are cleared. `server` (the entry
    /// returned by AniList) is folded into the local entry, keeping locally re-edited fields.
    pub fn queue_complete_with_entry(
        &self,
        id: i64,
        sent: &EntryPatch,
        server: Option<&ListEntry>,
    ) -> Result<CompleteOutcome> {
        self.write(|tx| {
            let item = get(tx, id)?.ok_or_else(|| StoreError::NotFound(format!("queue {id}")))?;
            let sent_action = item.in_flight_action.unwrap_or(item.action);

            if sent_action == QueueAction::Delete {
                if item.action == QueueAction::Delete {
                    remove(tx, id)?;
                    list::delete_entry(tx, item.anime_id)?;
                    return Ok(CompleteOutcome {
                        remaining: DirtyFields::empty(),
                        removed: true,
                    });
                }
                // Re-added while the delete was in flight: stays queued as an add.
                clear_flight(tx, id, true)?;
                return Ok(CompleteOutcome {
                    remaining: item.dirty,
                    removed: false,
                });
            }

            let keep = changed_since(&item.patch, sent);
            if let Some(server) = server
                && let Some(local) = list::get_entry(tx, item.anime_id)?
            {
                let mut merged = merge_server_entry(&local, server, keep);
                merged.pending_delete = local.pending_delete;
                list::save_entry(tx, &merged)?;
            }

            if item.action == QueueAction::Delete {
                clear_flight(tx, id, true)?;
                return Ok(CompleteOutcome {
                    remaining: DirtyFields::empty(),
                    removed: false,
                });
            }
            if keep.is_empty() {
                remove(tx, id)?;
                return Ok(CompleteOutcome {
                    remaining: keep,
                    removed: true,
                });
            }
            let patch = item.patch.restricted(keep);
            // AniList now has the sent progress; later edits are pending from there.
            if let Some(p) = sent.progress {
                set_base_progress(tx, id, p)?;
            }
            tx.execute(
                "UPDATE update_queue SET action = 'update', dirty = ?2, patch = ?3 WHERE id = ?1",
                params![id, keep.bits(), serde_json::to_string(&patch)?],
            )?;
            clear_flight(tx, id, true)?;
            Ok(CompleteOutcome {
                remaining: keep,
                removed: false,
            })
        })
    }

    /// Failure: keep the row, bump attempts, record the error, retry at `retry_at`.
    pub fn queue_fail(&self, id: i64, error: &str, retry_at: i64) -> Result<()> {
        self.write(|tx| {
            let n = tx.execute(
                "UPDATE update_queue SET attempts = attempts + 1, last_error = ?2,
                        next_attempt_at = ?3, in_flight = 0, in_flight_action = NULL
                 WHERE id = ?1",
                params![id, error, retry_at],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("queue {id}")));
            }
            Ok(())
        })
    }

    /// AniList rejected the change for good (#55): keep the row and the error so the pages can
    /// show it, but never retry it automatically. The next list pull reverts the entry.
    pub fn queue_fail_permanently(&self, id: i64, error: &str) -> Result<()> {
        self.write(|tx| {
            let n = tx.execute(
                "UPDATE update_queue SET attempts = attempts + 1, last_error = ?2,
                        failed_permanently = 1, in_flight = 0, in_flight_action = NULL
                 WHERE id = ?1",
                params![id, error],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("queue {id}")));
            }
            Ok(())
        })
    }

    /// Not sent for a reason that is not the item's fault (offline, rate limit): keep the row,
    /// clear any earlier error and try again at `retry_at`. The attempt does not count, so the
    /// page shows the change as waiting rather than failed.
    pub fn queue_postpone(&self, id: i64, retry_at: i64) -> Result<()> {
        self.write(|tx| {
            let n = tx.execute(
                "UPDATE update_queue SET last_error = NULL, next_attempt_at = ?2,
                        in_flight = 0, in_flight_action = NULL
                 WHERE id = ?1",
                params![id, retry_at],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("queue {id}")));
            }
            Ok(())
        })
    }

    /// Explicit user action only ("Clear queue"). Pending removals are restored locally.
    pub fn queue_clear(&self) -> Result<usize> {
        self.write(|tx| {
            tx.execute("UPDATE list_entry SET pending_delete = 0", [])?;
            Ok(tx.execute("DELETE FROM update_queue", [])?)
        })
    }
}

impl Store {
    /// HIST-03 "Merge": keep every queued change locally without sending it. The local
    /// entries already hold the edits; queued removals are carried out locally. Refuses
    /// (returns `None`) while an item is in flight. Returns how many items were merged.
    pub fn queue_merge(&self) -> Result<Option<usize>> {
        self.write(|tx| {
            let busy: i64 = tx.query_row(
                "SELECT COUNT(*) FROM update_queue WHERE in_flight = 1",
                [],
                |r| r.get(0),
            )?;
            if busy > 0 {
                return Ok(None);
            }
            tx.execute(
                "DELETE FROM list_entry WHERE pending_delete = 1
                   AND anime_id IN (SELECT anime_id FROM update_queue WHERE action = 'delete')",
                [],
            )?;
            tx.execute("UPDATE list_entry SET pending_delete = 0", [])?;
            Ok(Some(tx.execute("DELETE FROM update_queue", [])?))
        })
    }

    /// Whether any queued item is being sent right now (edits to the queue wait).
    pub fn queue_in_flight(&self) -> Result<bool> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM update_queue WHERE in_flight = 1",
                [],
                |r| r.get::<_, i64>(0),
            )? > 0)
        })
    }

    /// SYNC-11 "click to retry": make the anime's queued item due at `now`. A stuck item
    /// (#55) is sent once more.
    pub fn queue_retry_now(&self, anime_id: AnimeId, now: i64) -> Result<bool> {
        self.write(|tx| {
            Ok(tx.execute(
                "UPDATE update_queue SET next_attempt_at = ?2, failed_permanently = 0
                 WHERE anime_id = ?1 AND in_flight = 0",
                params![anime_id.0, now],
            )? > 0)
        })
    }
}

fn clear_flight(conn: &Connection, id: i64, reset_attempts: bool) -> Result<()> {
    conn.execute(
        "UPDATE update_queue SET in_flight = 0, in_flight_action = NULL,
                attempts = CASE WHEN ?2 THEN 0 ELSE attempts END,
                last_error = CASE WHEN ?2 THEN NULL ELSE last_error END
         WHERE id = ?1",
        params![id, reset_attempts],
    )?;
    Ok(())
}
