//! Cache policy: TTLs per kind (DATA-10), the total size and clearing (DATA-07). Clearing
//! never touches the update queue, the history, list entries or per-anime user settings.

use crate::caches::{AIRING_FETCHED_KEY, AIRING_PAST_KEY};
use crate::db::Store;
use crate::error::Result;
use std::path::PathBuf;

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

/// Time-to-live in seconds per cache kind (stale-while-revalidate: stale data is still shown).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheTtls {
    pub metadata_airing_secs: i64,
    pub metadata_finished_secs: i64,
    pub schedule_secs: i64,
    pub search_secs: i64,
    pub mapping_secs: i64,
    /// Mappings of airing anime: AniZip adds a new episode's title and still after it airs.
    pub mapping_airing_secs: i64,
    pub images_secs: i64,
}

impl Default for CacheTtls {
    fn default() -> Self {
        Self {
            metadata_airing_secs: HOUR,
            metadata_finished_secs: 7 * DAY,
            schedule_secs: HOUR,
            search_secs: DAY,
            mapping_secs: 7 * DAY,
            mapping_airing_secs: 6 * HOUR,
            images_secs: 7 * DAY,
        }
    }
}

/// A fetch timestamp is stale once `ttl` has elapsed (`fetched_at == 0` = never fetched).
pub fn is_stale(fetched_at: i64, ttl_secs: i64, now: i64) -> bool {
    fetched_at <= 0 || now - fetched_at >= ttl_secs
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CacheKind {
    Images,
    Metadata,
    Search,
    Schedule,
    Mapping,
}

impl CacheKind {
    /// Images last: when another kind fails, their files are still known.
    pub const ALL: [CacheKind; 5] = [
        CacheKind::Metadata,
        CacheKind::Search,
        CacheKind::Schedule,
        CacheKind::Mapping,
        CacheKind::Images,
    ];
}

/// Cached anime nothing but the cache needs. The list, the history, queued edits and the files
/// on disk take their titles from the others, and offline they could not be fetched again.
/// Unrecognized files have no `media_id`: one NULL would make `NOT IN` match nothing.
const UNUSED_ANIME: &str = "id NOT IN (SELECT anime_id FROM list_entry
     UNION SELECT anime_id FROM history UNION SELECT anime_id FROM update_queue
     UNION SELECT media_id FROM local_file WHERE media_id IS NOT NULL)";

impl Store {
    /// Approximate bytes [`Store::clear_caches`] frees: JSON size for the DB kinds, file size
    /// for images.
    pub fn cache_bytes(&self) -> Result<u64> {
        self.read(|c| {
            Ok(c.query_row(
                &format!(
                    "SELECT (SELECT COALESCE(SUM(bytes),0) FROM image_meta)
                     + (SELECT COALESCE(SUM(LENGTH(data)),0) FROM anime WHERE {UNUSED_ANIME})
                     + (SELECT COALESCE(SUM(LENGTH(key)+LENGTH(ids)),0) FROM search_cache)
                     + (SELECT COUNT(*) * 24 FROM airing)
                     + (SELECT COALESCE(SUM(LENGTH(data)),0) FROM mapping)"
                ),
                [],
                |r| r.get(0),
            )?)
        })
    }

    /// Clear every cache kind. Returns the image files the caller should delete.
    pub fn clear_caches(&self) -> Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        for kind in CacheKind::ALL {
            files.extend(self.clear_cache(kind)?);
        }
        Ok(files)
    }

    /// Clear one cache kind. Returns the image files the caller should delete for `Images`
    /// (empty otherwise). Metadata the list, the history, a queued edit or a file on disk
    /// needs is kept.
    pub fn clear_cache(&self, kind: CacheKind) -> Result<Vec<PathBuf>> {
        let out = self.write(|tx| {
            let mut files = Vec::new();
            match kind {
                CacheKind::Images => {
                    let mut st = tx.prepare("SELECT path FROM image_meta WHERE path <> ''")?;
                    files = st
                        .query_map([], |r| r.get::<_, String>(0).map(PathBuf::from))?
                        .collect::<rusqlite::Result<_>>()?;
                    drop(st);
                    tx.execute("DELETE FROM image_meta", [])?;
                }
                CacheKind::Metadata => {
                    tx.execute(&format!("DELETE FROM anime WHERE {UNUSED_ANIME}"), [])?;
                }
                CacheKind::Search => {
                    tx.execute("DELETE FROM search_cache", [])?;
                }
                CacheKind::Schedule => {
                    tx.execute("DELETE FROM airing", [])?;
                    tx.execute(
                        "DELETE FROM kv WHERE key IN (?1, ?2)",
                        [AIRING_FETCHED_KEY, AIRING_PAST_KEY],
                    )?;
                }
                CacheKind::Mapping => {
                    tx.execute("DELETE FROM mapping", [])?;
                }
            }
            Ok(files)
        });
        // After the write, as in `Store::write_metadata` (#251).
        if matches!(kind, CacheKind::Metadata | CacheKind::Mapping) {
            self.bump_metadata_version();
        }
        out
    }
}
