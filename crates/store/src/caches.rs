//! Persistent caches (DATA-11): search results, airing schedule, mappings, image metadata and the
//! local-file table.

use crate::db::{Store, opt};
use crate::error::Result;
use rusqlite::{Row, params};
use seiton_core::AnimeId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

// ---- search -----------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedSearch {
    pub ids: Vec<AnimeId>,
    pub fetched_at: i64,
}

// ---- airing -----------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiringRow {
    pub anime_id: AnimeId,
    pub episode: u32,
    /// Unix seconds.
    pub airing_at: i64,
}

/// What was asked of one stretch of the past (`Store::airing_past`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PastAiring {
    /// Fetched up to here (unix seconds).
    pub until: i64,
    /// The anime it was fetched for.
    pub ids: BTreeSet<u32>,
}

/// kv key: when the schedule was last refreshed.
pub(crate) const AIRING_FETCHED_KEY: &str = "schedule.fetched_at";
/// kv key: the stretches of the past that were fetched, as JSON.
pub(crate) const AIRING_PAST_KEY: &str = "schedule.past";

const KV_PUT: &str = "INSERT INTO kv(key, value) VALUES (?1, ?2)
     ON CONFLICT(key) DO UPDATE SET value = excluded.value";

fn put_airing(tx: &rusqlite::Transaction, rows: &[AiringRow], now: i64) -> Result<()> {
    let mut st = tx.prepare(
        "INSERT OR REPLACE INTO airing(anime_id, episode, airing_at, fetched_at)
         VALUES (?1,?2,?3,?4)",
    )?;
    for r in rows {
        st.execute(params![r.anime_id.0, r.episode, r.airing_at, now])?;
    }
    Ok(())
}

/// Forget what is cached of `ids` in `[from, to)`: the rows that replace it follow.
fn drop_airing(tx: &rusqlite::Transaction, ids: &[AnimeId], from: i64, to: i64) -> Result<()> {
    let mut st = tx
        .prepare("DELETE FROM airing WHERE anime_id = ?1 AND airing_at >= ?2 AND airing_at < ?3")?;
    for id in ids {
        st.execute(params![id.0, from, to])?;
    }
    Ok(())
}

// ---- mapping ----------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct CachedMapping {
    pub data: serde_json::Value,
    pub fetched_at: i64,
}

// ---- images -----------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImageMeta {
    pub url: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub path: String,
    pub bytes: u64,
    pub fetched_at: i64,
    /// Last failed fetch (retry cooldown).
    pub failed_at: Option<i64>,
}

fn image_row(r: &Row<'_>) -> rusqlite::Result<ImageMeta> {
    Ok(ImageMeta {
        url: r.get(0)?,
        etag: r.get(1)?,
        last_modified: r.get(2)?,
        path: r.get(3)?,
        bytes: r.get(4)?,
        fetched_at: r.get(5)?,
        failed_at: r.get(6)?,
    })
}

// ---- local files ------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocalFileRow {
    pub path: String,
    /// Parser output as JSON.
    pub parsed: serde_json::Value,
    pub media_id: Option<AnimeId>,
    pub episode: Option<u32>,
    /// First episode of a file that holds several, `episode` being the last (#430).
    pub first_episode: Option<u32>,
    /// Hydrated kind (main/special/nc/...).
    pub kind: String,
    /// Match pinned by the user: scans keep it as is (MATCH-16).
    pub locked: bool,
    /// Hidden from the library and never matched (MATCH-16).
    pub ignored: bool,
    pub mtime: i64,
    pub size: u64,
    /// Library folder the file was found under.
    pub root: String,
    /// Kept while its library folder is unavailable (unmounted drive).
    pub shelved: bool,
}

fn file_row(r: &Row<'_>) -> rusqlite::Result<LocalFileRow> {
    let parsed: String = r.get(1)?;
    Ok(LocalFileRow {
        path: r.get(0)?,
        parsed: serde_json::from_str(&parsed).unwrap_or_default(),
        media_id: r.get::<_, Option<u32>>(2)?.map(AnimeId),
        episode: r.get(3)?,
        kind: r.get(4)?,
        locked: r.get::<_, i64>(5)? != 0,
        ignored: r.get::<_, i64>(6)? != 0,
        mtime: r.get(7)?,
        size: r.get(8)?,
        root: r.get(9)?,
        shelved: r.get::<_, i64>(10)? != 0,
        first_episode: r.get(11)?,
    })
}

const FILE_COLS: &str =
    "path, parsed, media_id, episode, kind, locked, ignored, mtime, size, root, shelved,
     first_episode";

/// How a scan's row replaces the stored one. A scan never locks or ignores a file itself: it
/// hands back the rows it read when it started. So where either side is locked or ignored, the
/// stored match is at least as new (the user may have matched, unlocked or unmatched the file
/// while the scan ran, #241) and only the facts from the disk are updated.
fn scan_upsert() -> String {
    let matched = [
        "parsed",
        "media_id",
        "episode",
        "first_episode",
        "kind",
        "locked",
        "ignored",
    ]
    .map(|c| {
        format!(
            "{c} = CASE WHEN local_file.locked OR local_file.ignored OR excluded.locked
             OR excluded.ignored THEN local_file.{c} ELSE excluded.{c} END"
        )
    });
    format!(
        "ON CONFLICT(path) DO UPDATE SET {}, mtime = excluded.mtime, size = excluded.size,
         root = excluded.root, shelved = excluded.shelved",
        matched.join(", ")
    )
}

/// Store `f`. `on_conflict` says what happens to a stored row of the same path.
fn put_file(
    tx: &rusqlite::Transaction<'_>,
    f: &LocalFileRow,
    verb: &str,
    on_conflict: &str,
) -> Result<()> {
    tx.prepare_cached(&format!(
        "{verb} INTO local_file({FILE_COLS})
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12) {on_conflict}"
    ))?
    .execute(params![
        f.path,
        serde_json::to_string(&f.parsed)?,
        f.media_id.map(|m| m.0),
        f.episode,
        f.kind,
        f.locked,
        f.ignored,
        f.mtime,
        f.size,
        f.root,
        f.shelved,
        f.first_episode,
    ])?;
    Ok(())
}

/// A folder identified as an anime by its name (LIBR-10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalDirRow {
    pub path: String,
    pub media_id: AnimeId,
    pub root: String,
}

/// User actions on a library file (MATCH-16, Seanime `HandleUpdateLocalFiles`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileAction {
    /// Pin the current match (only files with a match can be locked).
    Lock,
    Unlock,
    /// Hide the file: clears the match and the lock.
    Ignore,
    Unignore,
    /// Forget the match so the next scan matches the file again.
    Unmatch,
}

impl Store {
    // search
    pub fn search_cache_get(&self, key: &str) -> Result<Option<CachedSearch>> {
        self.read(|c| {
            let row = opt(c.query_row(
                "SELECT ids, fetched_at FROM search_cache WHERE key = ?1",
                [key],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            ))?;
            row.map(|(ids, fetched_at)| {
                Ok(CachedSearch {
                    ids: serde_json::from_str(&ids)?,
                    fetched_at,
                })
            })
            .transpose()
        })
    }

    pub fn search_cache_put(&self, key: &str, ids: &[AnimeId], now: i64) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO search_cache(key, ids, fetched_at) VALUES (?1,?2,?3)",
                params![key, serde_json::to_string(ids)?, now],
            )?;
            Ok(())
        })
    }

    // airing
    /// A refresh of the schedule from `from` on, for the anime `ids`: it replaces what is ahead,
    /// and what `ids` had since `from`. Older rows stay: past air times hardly change.
    pub fn airing_refresh(
        &self,
        rows: &[AiringRow],
        ids: &[AnimeId],
        from: i64,
        now: i64,
    ) -> Result<()> {
        self.write(|tx| {
            tx.execute("DELETE FROM airing WHERE airing_at >= ?1", [now])?;
            drop_airing(tx, ids, from, now)?;
            put_airing(tx, rows, now)?;
            tx.execute(KV_PUT, (AIRING_FETCHED_KEY, now.to_string()))?;
            Ok(())
        })
    }

    /// Older rows of `ids`, fetched for `[from, until)`: the start of stretch `block` of the past.
    pub fn airing_add_past(
        &self,
        rows: &[AiringRow],
        ids: &[AnimeId],
        block: i64,
        from: i64,
        until: i64,
    ) -> Result<()> {
        let mut past = self.airing_past()?;
        let had = past.entry(block).or_default();
        let asked: BTreeSet<u32> = ids.iter().map(|id| id.0).collect();
        *had = if had.ids.is_subset(&asked) {
            PastAiring { until, ids: asked }
        } else {
            PastAiring {
                until: had.until.min(until),
                ids: &had.ids | &asked,
            }
        };
        let past = serde_json::to_string(&past)?;
        self.write(|tx| {
            drop_airing(tx, ids, from, until)?;
            put_airing(tx, rows, until)?;
            tx.execute(KV_PUT, (AIRING_PAST_KEY, past))?;
            Ok(())
        })
    }

    /// The stretches of the past that were fetched, by number.
    pub fn airing_past(&self) -> Result<BTreeMap<i64, PastAiring>> {
        Ok(self
            .kv_get(AIRING_PAST_KEY)?
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default())
    }

    /// Rows with `from <= airing_at < to`, soonest first.
    pub fn airing_between(&self, from: i64, to: i64) -> Result<Vec<AiringRow>> {
        self.read(|c| {
            let mut st = c.prepare(
                "SELECT anime_id, episode, airing_at FROM airing
                 WHERE airing_at >= ?1 AND airing_at < ?2 ORDER BY airing_at, anime_id",
            )?;
            let rows = st.query_map([from, to], |r| {
                Ok(AiringRow {
                    anime_id: AnimeId(r.get(0)?),
                    episode: r.get(1)?,
                    airing_at: r.get(2)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// When the schedule was last refreshed (None if never). Loading older days does not count.
    pub fn airing_fetched_at(&self) -> Result<Option<i64>> {
        if let Some(at) = self.kv_get(AIRING_FETCHED_KEY)? {
            return Ok(at.parse().ok());
        }
        // Cached by a version without the key.
        self.read(|c| Ok(c.query_row("SELECT MAX(fetched_at) FROM airing", [], |r| r.get(0))?))
    }

    // mapping
    pub fn mapping_get(&self, id: AnimeId) -> Result<Option<CachedMapping>> {
        self.read(|c| {
            let row = opt(c.query_row(
                "SELECT data, fetched_at FROM mapping WHERE anime_id = ?1",
                [id.0],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            ))?;
            row.map(|(d, fetched_at)| {
                Ok(CachedMapping {
                    data: serde_json::from_str(&d)?,
                    fetched_at,
                })
            })
            .transpose()
        })
    }

    pub fn mapping_put(&self, id: AnimeId, data: &serde_json::Value, now: i64) -> Result<()> {
        self.write_metadata(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO mapping(anime_id, data, fetched_at) VALUES (?1,?2,?3)",
                params![id.0, serde_json::to_string(data)?, now],
            )?;
            Ok(())
        })
    }

    // images
    pub fn image_get(&self, url: &str) -> Result<Option<ImageMeta>> {
        self.read(|c| {
            opt(c.query_row(
                "SELECT url, etag, last_modified, path, bytes, fetched_at, failed_at
                 FROM image_meta WHERE url = ?1",
                [url],
                image_row,
            ))
        })
    }

    pub fn image_put(&self, m: &ImageMeta) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO image_meta(url, etag, last_modified, path, bytes,
                    fetched_at, failed_at) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![
                    m.url,
                    m.etag,
                    m.last_modified,
                    m.path,
                    m.bytes,
                    m.fetched_at,
                    m.failed_at
                ],
            )?;
            Ok(())
        })
    }

    /// Record a failed fetch without losing an existing cached file entry.
    pub fn image_mark_failed(&self, url: &str, now: i64) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO image_meta(url, failed_at) VALUES (?1, ?2)
                 ON CONFLICT(url) DO UPDATE SET failed_at = excluded.failed_at",
                params![url, now],
            )?;
            Ok(())
        })
    }

    pub fn image_delete(&self, url: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute("DELETE FROM image_meta WHERE url = ?1", [url])?;
            Ok(())
        })
    }

    // local files
    pub fn local_file_put(&self, f: &LocalFileRow) -> Result<()> {
        self.write(|tx| put_file(tx, f, "INSERT OR REPLACE", ""))
    }

    /// One scan's result in one transaction: upsert `put`, delete `remove` (LIBR-05). What the
    /// user did to a file while the scan ran stays (see [`scan_upsert`]).
    pub fn local_files_apply(&self, put: &[LocalFileRow], remove: &[String]) -> Result<()> {
        let on_conflict = scan_upsert();
        self.write(|tx| {
            for f in put {
                put_file(tx, f, "INSERT", &on_conflict)?;
            }
            let mut del = tx.prepare_cached("DELETE FROM local_file WHERE path = ?1")?;
            for p in remove {
                del.execute([p])?;
            }
            Ok(())
        })
    }

    pub fn local_file_get(&self, path: &str) -> Result<Option<LocalFileRow>> {
        self.read(|c| {
            opt(c.query_row(
                &format!("SELECT {FILE_COLS} FROM local_file WHERE path = ?1"),
                [path],
                file_row,
            ))
        })
    }

    pub fn local_files(&self) -> Result<Vec<LocalFileRow>> {
        self.read(|c| {
            let mut st = c.prepare(&format!("SELECT {FILE_COLS} FROM local_file ORDER BY path"))?;
            let rows = st.query_map([], file_row)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// The library folders that stored files were found under.
    pub fn local_file_roots(&self) -> Result<Vec<String>> {
        self.read(|c| {
            let mut st =
                c.prepare("SELECT DISTINCT root FROM local_file WHERE root <> '' ORDER BY root")?;
            let rows = st.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn local_files_for_media(&self, id: AnimeId) -> Result<Vec<LocalFileRow>> {
        self.read(|c| {
            let mut st = c.prepare(&format!(
                "SELECT {FILE_COLS} FROM local_file WHERE media_id = ?1 ORDER BY episode, path"
            ))?;
            let rows = st.query_map([id.0], file_row)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn local_file_set_locked(&self, path: &str, locked: bool) -> Result<bool> {
        self.write(|tx| {
            Ok(tx.execute(
                "UPDATE local_file SET locked = ?2 WHERE path = ?1",
                params![path, locked],
            )? > 0)
        })
    }

    pub fn local_file_set_ignored(&self, path: &str, ignored: bool) -> Result<bool> {
        self.write(|tx| {
            Ok(tx.execute(
                "UPDATE local_file SET ignored = ?2 WHERE path = ?1",
                params![path, ignored],
            )? > 0)
        })
    }

    /// Manual match (MATCH-11/16, #241): this file is main episode `episode` of `media`, locked
    /// so scans keep it. `None` clears the match and the lock.
    pub fn local_file_set_match(
        &self,
        path: &str,
        media: Option<AnimeId>,
        episode: Option<u32>,
    ) -> Result<bool> {
        self.local_file_set_episodes(path, media, None, episode)
    }

    /// [`Self::local_file_set_match`] for a file that may hold several episodes, from `first`.
    pub fn local_file_set_episodes(
        &self,
        path: &str,
        media: Option<AnimeId>,
        first: Option<u32>,
        episode: Option<u32>,
    ) -> Result<bool> {
        self.write(|tx| {
            Ok(tx.execute(
                "UPDATE local_file SET media_id = ?2, episode = ?3, locked = ?4, ignored = 0,
                 kind = CASE WHEN ?2 IS NULL THEN '' ELSE 'main' END, first_episode = ?5
                 WHERE path = ?1",
                params![path, media.map(|m| m.0), episode, media.is_some(), first],
            )? > 0)
        })
    }

    /// Apply a user action to a file (MATCH-16). Returns false when the path is unknown or
    /// the action does not apply (locking an unmatched file).
    pub fn local_file_action(&self, path: &str, action: FileAction) -> Result<bool> {
        let sql = match action {
            FileAction::Lock => {
                "UPDATE local_file SET locked = 1 WHERE path = ?1 AND media_id IS NOT NULL"
            }
            FileAction::Unlock => "UPDATE local_file SET locked = 0 WHERE path = ?1",
            FileAction::Ignore => {
                "UPDATE local_file SET ignored = 1, locked = 0, media_id = NULL, episode = NULL,
                 first_episode = NULL, kind = '' WHERE path = ?1"
            }
            // mtime 0 makes the next incremental scan parse the file again.
            FileAction::Unignore => {
                "UPDATE local_file SET ignored = 0, locked = 0, mtime = 0 WHERE path = ?1"
            }
            FileAction::Unmatch => {
                "UPDATE local_file SET media_id = NULL, episode = NULL, first_episode = NULL,
                 kind = '', locked = 0, ignored = 0 WHERE path = ?1"
            }
        };
        self.write(|tx| Ok(tx.execute(sql, [path])? > 0))
    }

    /// A file or folder was renamed on disk: move its row, or the rows of every file inside
    /// the folder (match and flags kept).
    pub fn local_file_rename(&self, from: &str, to: &str) -> Result<bool> {
        self.write(|tx| {
            tx.execute("DELETE FROM local_file WHERE path = ?1", [to])?;
            Ok(tx.execute(
                "UPDATE OR REPLACE local_file SET path = ?2 || substr(path, length(?1) + 1)
                 WHERE path = ?1 OR substr(path, 1, length(?1) + 1) IN (?1 || '/', ?1 || '\\')",
                params![from, to],
            )? > 0)
        })
    }

    pub fn local_file_delete(&self, path: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute("DELETE FROM local_file WHERE path = ?1", [path])?;
            Ok(())
        })
    }

    // local folders (LIBR-10)
    pub fn local_dirs(&self) -> Result<Vec<LocalDirRow>> {
        self.read(|c| {
            let mut st = c.prepare("SELECT path, media_id, root FROM local_dir ORDER BY path")?;
            let rows = st.query_map([], |r| {
                Ok(LocalDirRow {
                    path: r.get(0)?,
                    media_id: AnimeId(r.get(1)?),
                    root: r.get(2)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Replace the identified folders of the scanned `roots`; other roots keep theirs (an
    /// unmounted drive keeps its folders).
    pub fn local_dirs_replace(&self, roots: &[String], dirs: &[LocalDirRow]) -> Result<()> {
        self.write(|tx| {
            let mut del = tx.prepare_cached("DELETE FROM local_dir WHERE root = ?1")?;
            for r in roots {
                del.execute([r])?;
            }
            let mut ins = tx.prepare_cached(
                "INSERT OR REPLACE INTO local_dir(path, media_id, root) VALUES (?1, ?2, ?3)",
            )?;
            for d in dirs {
                ins.execute(params![d.path, d.media_id.0, d.root])?;
            }
            Ok(())
        })
    }

    /// Drop files and folders of library folders that were removed from the settings.
    pub fn local_files_retain_roots(&self, roots: &[String]) -> Result<usize> {
        self.write(|tx| {
            let keep: std::collections::HashSet<&str> = roots.iter().map(String::as_str).collect();
            let mut st = tx.prepare(
                "SELECT DISTINCT root FROM local_file UNION SELECT DISTINCT root FROM local_dir",
            )?;
            let all: Vec<String> = st
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let mut n = 0;
            for r in all.iter().filter(|r| !keep.contains(r.as_str())) {
                n += tx.execute("DELETE FROM local_file WHERE root = ?1", [r])?;
                tx.execute("DELETE FROM local_dir WHERE root = ?1", [r])?;
            }
            Ok(n)
        })
    }
}
