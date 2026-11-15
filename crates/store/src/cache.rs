//! Cache policy: TTLs per kind (DATA-10), sizes and clearing per kind (DATA-07).
//! Clearing never touches the update queue, list entries or per-anime user settings.

use crate::db::Store;
use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

/// Time-to-live in seconds per cache kind (stale-while-revalidate: stale data is still shown).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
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
    History,
}

impl CacheKind {
    pub const ALL: [CacheKind; 6] = [
        CacheKind::Images,
        CacheKind::Metadata,
        CacheKind::Search,
        CacheKind::Schedule,
        CacheKind::Mapping,
        CacheKind::History,
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheSize {
    pub rows: u64,
    /// Approximate payload bytes (JSON size for DB kinds, file size for images).
    pub bytes: u64,
}

impl Store {
    pub fn cache_size(&self, kind: CacheKind) -> Result<CacheSize> {
        let sql = match kind {
            CacheKind::Images => "SELECT COUNT(*), COALESCE(SUM(bytes),0) FROM image_meta",
            CacheKind::Metadata => "SELECT COUNT(*), COALESCE(SUM(LENGTH(data)),0) FROM anime",
            CacheKind::Search => {
                "SELECT COUNT(*), COALESCE(SUM(LENGTH(key)+LENGTH(ids)),0) FROM search_cache"
            }
            CacheKind::Schedule => "SELECT COUNT(*), COUNT(*) * 24 FROM airing",
            CacheKind::Mapping => "SELECT COUNT(*), COALESCE(SUM(LENGTH(data)),0) FROM mapping",
            CacheKind::History => {
                "SELECT COUNT(*), COALESCE(SUM(LENGTH(details)+32),0) FROM history"
            }
        };
        self.read(|c| {
            Ok(c.query_row(sql, [], |r| {
                Ok(CacheSize {
                    rows: r.get(0)?,
                    bytes: r.get(1)?,
                })
            })?)
        })
    }

    pub fn cache_sizes(&self) -> Result<Vec<(CacheKind, CacheSize)>> {
        CacheKind::ALL
            .iter()
            .map(|&k| Ok((k, self.cache_size(k)?)))
            .collect()
    }

    /// Clear one cache kind. Returns the image files the caller should delete for `Images`
    /// (empty otherwise). Metadata for anime with a queued edit is kept.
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
                    tx.execute(
                        "DELETE FROM anime WHERE id NOT IN (SELECT anime_id FROM update_queue)",
                        [],
                    )?;
                }
                CacheKind::Search => {
                    tx.execute("DELETE FROM search_cache", [])?;
                }
                CacheKind::Schedule => {
                    tx.execute("DELETE FROM airing", [])?;
                }
                CacheKind::Mapping => {
                    tx.execute("DELETE FROM mapping", [])?;
                }
                CacheKind::History => {
                    tx.execute("DELETE FROM history", [])?;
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
