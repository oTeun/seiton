//! Persistence (section 4.1) on the shared SQLite [`Store`]. The torrent tables are owned by
//! this crate and migrated with their own version counter (`kv` key
//! `torrent.schema_version`) so they never collide with `seiton-store` migrations.

use crate::automatic::{CheckSummary, Rank, Waiting};
use crate::download::{DownloadOrigin, DownloadRequest, DownloadState, FileSelection};
use crate::feed::upgrade_feed_url;
use crate::filter::{
    Condition, DiscardOption, Element, Filter, FilterAction, MatchMode, Operator, RankBy, RankOrder,
};
use crate::model::{ArchiveSet, FeedSource, MediaId, RawItem, SourceKind};
use crate::prefs::{LegacyProfile, LegacyRule};
use crate::settings::{ClientKind, TorrentSettings};
use rusqlite::{OptionalExtension, Row, params};
use seiton_store::{Result, Store, StoreError};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const MIGRATIONS: &[&str] = &[
    include_str!("sql/001_torrents.sql"),
    include_str!("sql/002_download_add_to_list.sql"),
    include_str!("sql/003_automatic_waiting.sql"),
    include_str!("sql/004_rank_filters.sql"),
];
const VERSION_KEY: &str = "torrent.schema_version";
const SETTINGS_KEY: &str = "torrent.settings";
/// The last check's summary for the Torrents status card (8.11.4).
const LAST_CHECK_KEY: &str = "torrent.last_check";
/// The notice shown once after the auto-downloader's rules became Torrent preferences (#165).
const RULES_NOTICE_KEY: &str = "torrent.rules_notice";
/// Most search snapshots kept (LRU by fetch time).
pub const MAX_QUERY_SNAPSHOTS: usize = 30;
/// Notified-set cap (D-14).
pub const MAX_NOTIFIED: usize = 2000;

/// A stored raw feed result.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub source_id: String,
    pub query_key: String,
    pub fetched_at: i64,
    pub http_status: Option<u16>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub channel_title: String,
    pub channel_link: String,
    pub items: Vec<RawItem>,
}

/// An archive row (16).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveEntry {
    pub id: i64,
    pub title: String,
    pub info_hash: Option<String>,
    pub media_id: Option<MediaId>,
    pub episode: Option<u32>,
    pub source_id: Option<String>,
    /// `downloaded`, `discarded`, `discard_all`, `rule`.
    pub reason: String,
    pub created_at: i64,
}

/// What happened to the auto-downloader's rules (#165), for the one-time notice.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RulesNotice {
    /// Titles of the anime whose rules became Torrent preferences.
    pub converted: Vec<String>,
    /// What could not come along, in plain sentences.
    pub notes: Vec<String>,
    /// Automatic downloads were switched on because the auto-downloader was on.
    pub turned_on: bool,
}

/// Per-anime search preferences (MEDIA-13).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimePrefs {
    /// Search title override (empty = default).
    pub search_title: String,
    pub use_first_synonym: bool,
}

fn json<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_default()
}
fn from_json<T: for<'a> Deserialize<'a> + Default>(s: &str) -> T {
    serde_json::from_str(s).unwrap_or_default()
}

/// Typed access to the torrent tables. Cheap to clone.
#[derive(Clone)]
pub struct TorrentDb {
    store: Store,
}

impl TorrentDb {
    /// Wrap the store and apply pending torrent migrations.
    pub fn open(store: Store) -> Result<Self> {
        let db = TorrentDb { store };
        db.migrate()?;
        Ok(db)
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    fn migrate(&self) -> Result<()> {
        let current: usize = self
            .store
            .kv_get(VERSION_KEY)?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        if current > MIGRATIONS.len() {
            return Err(StoreError::NewerSchema {
                found: current as u32,
                supported: MIGRATIONS.len() as u32,
            });
        }
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
            self.store.write(|tx| {
                tx.execute_batch(sql)?;
                tx.execute(
                    "INSERT INTO kv(key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    (VERSION_KEY, (i + 1).to_string()),
                )?;
                Ok(())
            })?;
        }
        // Jobs killed in flight restart from the queue (14.7). One that waits for its file list
        // is already in the client and keeps waiting (#256).
        self.store.write(|tx| {
            tx.execute(
                "UPDATE torrent_download SET state = 'queued' WHERE state IN ('fetching','adding')",
                [],
            )?;
            Ok(())
        })
    }

    // ---- settings ---------------------------------------------------------------------

    pub fn settings(&self) -> TorrentSettings {
        self.store
            .kv_get(SETTINGS_KEY)
            .ok()
            .flatten()
            .map(|s| from_json::<TorrentSettings>(&s))
            .unwrap_or_default()
            .validated()
    }

    pub fn save_settings(&self, s: &TorrentSettings) -> Result<()> {
        self.store.kv_set(SETTINGS_KEY, &json(s))
    }

    // ---- sources ----------------------------------------------------------------------

    /// Built-in presets overlaid with stored rows, plus custom sources; by position.
    pub fn sources(&self) -> Result<Vec<FeedSource>> {
        let stored: Vec<FeedSource> = self.store.read(|c| {
            let mut st = c.prepare(
                "SELECT id, name, kind, latest_url, search_url, enabled, builtin, position FROM torrent_source",
            )?;
            let rows = st.query_map([], |r| {
                let kind: String = r.get(2)?;
                Ok(FeedSource {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    kind: SourceKind::parse(&kind),
                    // Sources saved before a host moved (#5) follow it.
                    latest_url: upgrade_feed_url(&r.get::<_, String>(3)?),
                    search_url: r.get::<_, Option<String>>(4)?.map(|u| upgrade_feed_url(&u)),
                    enabled: r.get(5)?,
                    builtin: r.get(6)?,
                    position: r.get(7)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let mut out = crate::feed::builtin_sources();
        for s in stored {
            match out.iter_mut().find(|b| b.id == s.id) {
                Some(b) => *b = FeedSource { builtin: true, ..s },
                None => out.push(s),
            }
        }
        out.sort_by_key(|s| s.position);
        Ok(out)
    }

    pub fn source(&self, id: &str) -> Result<Option<FeedSource>> {
        Ok(self.sources()?.into_iter().find(|s| s.id == id))
    }

    pub fn save_source(&self, s: &FeedSource) -> Result<()> {
        self.store.write(|tx| {
            tx.execute(
                "INSERT INTO torrent_source(id, name, kind, latest_url, search_url, enabled, builtin, position)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
                 ON CONFLICT(id) DO UPDATE SET name=excluded.name, kind=excluded.kind,
                   latest_url=excluded.latest_url, search_url=excluded.search_url,
                   enabled=excluded.enabled, builtin=excluded.builtin, position=excluded.position",
                params![
                    s.id,
                    s.name,
                    s.kind.map_or("", SourceKind::as_str),
                    s.latest_url,
                    s.search_url,
                    s.enabled,
                    s.builtin,
                    s.position
                ],
            )?;
            Ok(())
        })
    }

    /// Delete a custom source, or reset a built-in one to its preset.
    pub fn delete_source(&self, id: &str) -> Result<()> {
        self.store.write(|tx| {
            tx.execute("DELETE FROM torrent_source WHERE id = ?1", [id])?;
            Ok(())
        })
    }

    // ---- snapshots ----------------------------------------------------------------------

    pub fn snapshot(&self, source_id: &str, query_key: &str) -> Result<Option<Snapshot>> {
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT fetched_at, http_status, etag, last_modified, channel_title, channel_link, items_json
                 FROM torrent_feed_snapshot WHERE source_id = ?1 AND query_key = ?2",
                [source_id, query_key],
                |r| {
                    let items: String = r.get(6)?;
                    Ok(Snapshot {
                        source_id: source_id.into(),
                        query_key: query_key.into(),
                        fetched_at: r.get(0)?,
                        http_status: r.get(1)?,
                        etag: r.get(2)?,
                        last_modified: r.get(3)?,
                        channel_title: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                        channel_link: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                        items: from_json(&items),
                    })
                },
            )
            .optional()?)
        })
    }

    /// Upsert a snapshot and trim search snapshots to [`MAX_QUERY_SNAPSHOTS`].
    pub fn put_snapshot(&self, s: &Snapshot) -> Result<()> {
        self.store.write(|tx| {
            tx.execute(
                "INSERT INTO torrent_feed_snapshot(source_id, query_key, fetched_at, http_status, etag,
                   last_modified, channel_title, channel_link, item_count, items_json)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
                 ON CONFLICT(source_id, query_key) DO UPDATE SET fetched_at=excluded.fetched_at,
                   http_status=excluded.http_status, etag=excluded.etag, last_modified=excluded.last_modified,
                   channel_title=excluded.channel_title, channel_link=excluded.channel_link,
                   item_count=excluded.item_count, items_json=excluded.items_json",
                params![
                    s.source_id,
                    s.query_key,
                    s.fetched_at,
                    s.http_status,
                    s.etag,
                    s.last_modified,
                    s.channel_title,
                    s.channel_link,
                    s.items.len() as i64,
                    json(&s.items)
                ],
            )?;
            tx.execute(
                "DELETE FROM torrent_feed_snapshot WHERE query_key != '' AND rowid NOT IN (
                   SELECT rowid FROM torrent_feed_snapshot WHERE query_key != ''
                   ORDER BY fetched_at DESC LIMIT ?1)",
                [MAX_QUERY_SNAPSHOTS as i64],
            )?;
            Ok(())
        })
    }

    /// Mark a snapshot as checked (304) without replacing its items.
    pub fn touch_snapshot(&self, source_id: &str, query_key: &str, at: i64) -> Result<()> {
        self.store.write(|tx| {
            tx.execute(
                "UPDATE torrent_feed_snapshot SET fetched_at = ?3 WHERE source_id = ?1 AND query_key = ?2",
                params![source_id, query_key, at],
            )?;
            Ok(())
        })
    }

    /// (count, bytes of item JSON) for the cache page; `search` selects query snapshots.
    pub fn snapshot_stats(&self, search: bool) -> Result<(usize, u64)> {
        let cond = if search {
            "query_key != ''"
        } else {
            "query_key = ''"
        };
        self.store.read(|c| {
            Ok(c.query_row(
                &format!("SELECT COUNT(*), COALESCE(SUM(LENGTH(items_json)),0) FROM torrent_feed_snapshot WHERE {cond}"),
                [],
                |r| Ok((r.get::<_, i64>(0)? as usize, r.get::<_, i64>(1)? as u64)),
            )?)
        })
    }

    pub fn clear_snapshots(&self, search: bool) -> Result<usize> {
        let cond = if search {
            "query_key != ''"
        } else {
            "query_key = ''"
        };
        self.store.write(|tx| {
            Ok(tx.execute(
                &format!("DELETE FROM torrent_feed_snapshot WHERE {cond}"),
                [],
            )?)
        })
    }

    // ---- filters ------------------------------------------------------------------------

    pub fn filters(&self) -> Result<Vec<Filter>> {
        self.store.read(|c| {
            let mut st = c.prepare(
                "SELECT id, name, enabled, action, match_mode, option, rank_element, rank_order
                 FROM torrent_filter ORDER BY position, id",
            )?;
            let mut filters: Vec<Filter> = st
                .query_map([], |r| {
                    let action: String = r.get(3)?;
                    let mm: String = r.get(4)?;
                    let opt: String = r.get(5)?;
                    let rank_el: String = r.get(6)?;
                    let rank_order: String = r.get(7)?;
                    let default = RankBy::default();
                    Ok(Filter {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        enabled: r.get(2)?,
                        action: FilterAction::from_shortcode(&action).unwrap_or_default(),
                        match_mode: MatchMode::from_shortcode(&mm).unwrap_or_default(),
                        option: DiscardOption::from_shortcode(&opt).unwrap_or_default(),
                        anime_ids: Vec::new(),
                        conditions: Vec::new(),
                        rank: RankBy {
                            element: Element::from_shortcode(&rank_el)
                                .filter(|e| Element::RANKABLE.contains(e))
                                .unwrap_or(default.element),
                            order: RankOrder::from_shortcode(&rank_order).unwrap_or(default.order),
                        },
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            let mut cs = c.prepare(
                "SELECT element, operator, value FROM torrent_filter_condition WHERE filter_id = ?1 ORDER BY position",
            )?;
            let mut an = c.prepare("SELECT media_id FROM torrent_filter_anime WHERE filter_id = ?1 ORDER BY rowid")?;
            for f in &mut filters {
                f.conditions = cs
                    .query_map([f.id], |r| {
                        let e: String = r.get(0)?;
                        let o: String = r.get(1)?;
                        Ok((e, o, r.get::<_, String>(2)?))
                    })?
                    .filter_map(|r| r.ok())
                    .filter_map(|(e, o, v)| {
                        Some(Condition::new(Element::from_shortcode(&e)?, Operator::from_shortcode(&o)?, v))
                    })
                    .collect();
                f.anime_ids = an
                    .query_map([f.id], |r| r.get::<_, u32>(0))?
                    .filter_map(|r| r.ok())
                    .map(MediaId)
                    .collect();
            }
            Ok(filters)
        })
    }

    /// Replace the whole filter list (settings OK / import / reset). Returns the stored list
    /// with ids.
    pub fn replace_filters(&self, filters: &[Filter]) -> Result<Vec<Filter>> {
        self.store.write(|tx| {
            tx.execute("DELETE FROM torrent_filter", [])?;
            for (pos, f) in filters.iter().enumerate() {
                tx.execute(
                    "INSERT INTO torrent_filter(position, name, enabled, action, match_mode, option,
                       rank_element, rank_order)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                    params![
                        pos as i64,
                        f.name,
                        f.enabled,
                        f.action.shortcode(),
                        f.match_mode.shortcode(),
                        f.option.shortcode(),
                        f.rank.element.shortcode(),
                        f.rank.order.shortcode()
                    ],
                )?;
                let id = tx.last_insert_rowid();
                for (i, c) in f.conditions.iter().enumerate() {
                    tx.execute(
                        "INSERT INTO torrent_filter_condition(filter_id, position, element, operator, value)
                         VALUES (?1,?2,?3,?4,?5)",
                        params![id, i as i64, c.element.shortcode(), c.op.shortcode(), c.value],
                    )?;
                }
                for a in &f.anime_ids {
                    tx.execute(
                        "INSERT OR IGNORE INTO torrent_filter_anime(filter_id, media_id) VALUES (?1, ?2)",
                        params![id, a.0],
                    )?;
                }
            }
            Ok(())
        })?;
        self.filters()
    }

    // ---- archive ------------------------------------------------------------------------

    pub fn archive(&self) -> Result<Vec<ArchiveEntry>> {
        self.store.read(|c| {
            let mut st = c.prepare(
                "SELECT id, title, info_hash, media_id, episode, source_id, reason, created_at
                 FROM torrent_archive ORDER BY id DESC",
            )?;
            let rows = st.query_map([], |r| {
                Ok(ArchiveEntry {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    info_hash: r.get(2)?,
                    media_id: r.get::<_, Option<u32>>(3)?.map(MediaId),
                    episode: r.get(4)?,
                    source_id: r.get(5)?,
                    reason: r.get(6)?,
                    created_at: r.get(7)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn archive_set(&self) -> Result<ArchiveSet> {
        let mut s = ArchiveSet::default();
        for e in self.archive()? {
            if let Some(h) = e.info_hash {
                s.hashes.insert(h.to_ascii_lowercase());
            }
            s.titles.insert(e.title);
        }
        Ok(s)
    }

    /// Add titles (no-op for present titles) and trim to `limit` (0 = do not persist).
    pub fn archive_add(&self, entries: &[ArchiveEntry], limit: u32) -> Result<()> {
        if limit == 0 {
            return Ok(());
        }
        self.store.write(|tx| {
            for e in entries {
                tx.execute(
                    "INSERT OR IGNORE INTO torrent_archive(title, info_hash, media_id, episode, source_id, reason, created_at)
                     VALUES (?1,?2,?3,?4,?5,?6,?7)",
                    params![
                        e.title,
                        e.info_hash.as_ref().map(|h| h.to_ascii_lowercase()),
                        e.media_id.map(|m| m.0),
                        e.episode,
                        e.source_id,
                        e.reason,
                        e.created_at
                    ],
                )?;
            }
            tx.execute(
                "DELETE FROM torrent_archive WHERE id NOT IN (SELECT id FROM torrent_archive ORDER BY id DESC LIMIT ?1)",
                [i64::from(limit)],
            )?;
            Ok(())
        })
    }

    pub fn archive_remove(&self, ids: &[i64]) -> Result<()> {
        self.store.write(|tx| {
            for id in ids {
                tx.execute("DELETE FROM torrent_archive WHERE id = ?1", [id])?;
            }
            Ok(())
        })
    }

    /// Clear the archive and the notified set.
    pub fn archive_clear(&self) -> Result<usize> {
        self.store.write(|tx| {
            tx.execute("DELETE FROM torrent_notified", [])?;
            Ok(tx.execute("DELETE FROM torrent_archive", [])?)
        })
    }

    // ---- notified set (D-14) ------------------------------------------------------------

    /// Insert keys; returns the ones that were new.
    pub fn notify_new(&self, keys: &[String], now: i64) -> Result<Vec<String>> {
        self.store.write(|tx| {
            let mut fresh = Vec::new();
            for k in keys {
                if tx.execute("INSERT OR IGNORE INTO torrent_notified(key, at) VALUES (?1, ?2)", params![k, now])? > 0 {
                    fresh.push(k.clone());
                }
            }
            tx.execute(
                "DELETE FROM torrent_notified WHERE key NOT IN (SELECT key FROM torrent_notified ORDER BY at DESC LIMIT ?1)",
                [MAX_NOTIFIED as i64],
            )?;
            Ok(fresh)
        })
    }

    // ---- downloads ----------------------------------------------------------------------

    fn download_row(r: &Row<'_>) -> rusqlite::Result<DownloadRequest> {
        let fs: Option<String> = r.get(13)?;
        let low: Option<u32> = r.get(11)?;
        let high: Option<u32> = r.get(12)?;
        Ok(DownloadRequest {
            id: r.get(0)?,
            origin: DownloadOrigin::parse(&r.get::<_, String>(1)?),
            title: r.get(4)?,
            link: r.get(5)?,
            magnet: r.get(6)?,
            info_hash: r.get(7)?,
            info_link: r.get(8)?,
            source_id: r.get::<_, Option<String>>(9)?.unwrap_or_default(),
            media_id: r.get::<_, Option<u32>>(10)?.map(MediaId),
            episode: low.zip(high),
            file_selection: fs.and_then(|s| serde_json::from_str::<FileSelection>(&s).ok()),
            destination: r.get::<_, Option<String>>(14)?.map(PathBuf::from),
            client: ClientKind::parse(&r.get::<_, String>(15)?),
            state: DownloadState::parse(&r.get::<_, String>(16)?),
            attempts: r.get(17)?,
            last_error: r.get(18)?,
            next_attempt_at: r.get(19)?,
            torrent_file: r.get::<_, Option<String>>(20)?.map(PathBuf::from),
            created_at: r.get(21)?,
            updated_at: r.get(22)?,
            assign_folder: r.get(23)?,
            add_to_list: r.get(24)?,
        })
    }

    // `rule_id` and `autodl_item_id` (columns 2 and 3) belonged to the removed auto-downloader.
    const DL_COLS: &'static str = "id, origin, rule_id, autodl_item_id, title, link, magnet, info_hash, info_link,
        source_id, media_id, episode_low, episode_high, file_selection, destination, client, state, attempts,
        last_error, next_attempt_at, torrent_file, created_at, updated_at, assign_folder, add_to_list";

    pub fn downloads(&self) -> Result<Vec<DownloadRequest>> {
        self.store.read(|c| {
            let mut st = c.prepare(&format!(
                "SELECT {} FROM torrent_download ORDER BY id",
                Self::DL_COLS
            ))?;
            Ok(st
                .query_map([], Self::download_row)?
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn download(&self, id: i64) -> Result<Option<DownloadRequest>> {
        self.store.read(|c| {
            Ok(c.query_row(
                &format!(
                    "SELECT {} FROM torrent_download WHERE id = ?1",
                    Self::DL_COLS
                ),
                [id],
                Self::download_row,
            )
            .optional()?)
        })
    }

    /// Insert a job unless one with the same hash (or link) is active (held ones included,
    /// #285). Returns the new id. The job starts queued, or held when `d.state` says so.
    pub fn enqueue_download(&self, d: &DownloadRequest, now: i64) -> Result<Option<i64>> {
        let state = if d.state == DownloadState::Held {
            DownloadState::Held
        } else {
            DownloadState::Queued
        };
        self.store.write(|tx| {
            let dup: Option<i64> = tx
                .query_row(
                    "SELECT id FROM torrent_download
                     WHERE state IN ('queued','held','fetching','adding','awaiting_files')
                     AND ((info_hash IS NOT NULL AND info_hash = ?1) OR link = ?2) LIMIT 1",
                    params![d.info_hash, d.link],
                    |r| r.get(0),
                )
                .optional()?;
            if dup.is_some() {
                return Ok(None);
            }
            tx.execute(
                "INSERT INTO torrent_download(origin, title, link, magnet, info_hash,
                   info_link, source_id, media_id, episode_low, episode_high, file_selection, destination, client,
                   state, attempts, created_at, updated_at, assign_folder, add_to_list)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?17,0,?14,?14,?15,?16)",
                params![
                    d.origin.as_str(),
                    d.title,
                    d.link,
                    d.magnet,
                    d.info_hash,
                    d.info_link,
                    d.source_id,
                    d.media_id.map(|m| m.0),
                    d.episode.map(|e| e.0),
                    d.episode.map(|e| e.1),
                    d.file_selection.as_ref().map(json),
                    d.destination.as_ref().map(|p| p.to_string_lossy().into_owned()),
                    d.client.as_str(),
                    now,
                    d.assign_folder,
                    d.add_to_list,
                    state.as_str()
                ],
            )?;
            Ok(Some(tx.last_insert_rowid()))
        })
    }

    /// Next job due at `now` (FIFO): a queued one, or one waiting for its file list (#256).
    pub fn next_download(&self, now: i64) -> Result<Option<DownloadRequest>> {
        self.store.read(|c| {
            Ok(c.query_row(
                &format!(
                    "SELECT {} FROM torrent_download WHERE state IN ('queued','awaiting_files')
                     AND (next_attempt_at IS NULL OR next_attempt_at <= ?1) ORDER BY id LIMIT 1",
                    Self::DL_COLS
                ),
                [now],
                Self::download_row,
            )
            .optional()?)
        })
    }

    /// Earliest `next_attempt_at` of the jobs [`Self::next_download`] returns (`now` for jobs
    /// without one).
    pub fn next_download_due(&self) -> Result<Option<i64>> {
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT MIN(COALESCE(next_attempt_at, 0)) FROM torrent_download
                 WHERE state IN ('queued','awaiting_files')",
                [],
                |r| r.get(0),
            )?)
        })
    }

    /// "Start all" (#285): every held job joins the queue. Returns how many.
    pub fn start_held_downloads(&self, now: i64) -> Result<usize> {
        self.store.write(|tx| {
            Ok(tx.execute(
                "UPDATE torrent_download SET state = 'queued', next_attempt_at = NULL, updated_at = ?1
                 WHERE state = 'held'",
                [now],
            )?)
        })
    }

    /// The jobs of `client` (queued or waiting for their file list) wait until at least
    /// `until`: the client was found closed or starting, and one check per pass is enough
    /// (#285). Later retry times stay.
    pub fn defer_client_jobs(&self, client: ClientKind, until: i64) -> Result<()> {
        self.store.write(|tx| {
            tx.execute(
                "UPDATE torrent_download SET next_attempt_at = MAX(COALESCE(next_attempt_at, 0), ?2)
                 WHERE client = ?1 AND state IN ('queued','awaiting_files')",
                params![client.as_str(), until],
            )?;
            Ok(())
        })
    }

    /// The jobs of `client` that wait for it (no error, a later `next_attempt_at`) are due at
    /// `now`: the client answers or was started (#285). Jobs retrying after a real error keep
    /// their time. Returns how many.
    pub fn wake_client_jobs(&self, client: ClientKind, now: i64) -> Result<usize> {
        self.store.write(|tx| {
            Ok(tx.execute(
                "UPDATE torrent_download SET next_attempt_at = ?2
                 WHERE client = ?1 AND state IN ('queued','awaiting_files')
                 AND last_error IS NULL AND next_attempt_at > ?2",
                params![client.as_str(), now],
            )?)
        })
    }

    /// Jobs of `client` that need it: queued or waiting for their file list (#285).
    pub fn client_job_count(&self, client: ClientKind) -> Result<usize> {
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM torrent_download
                 WHERE client = ?1 AND state IN ('queued','awaiting_files')",
                [client.as_str()],
                |r| r.get::<_, i64>(0),
            )? as usize)
        })
    }

    pub fn update_download(&self, d: &DownloadRequest, now: i64) -> Result<()> {
        self.store.write(|tx| {
            tx.execute(
                "UPDATE torrent_download SET state=?2, attempts=?3, last_error=?4, next_attempt_at=?5,
                   torrent_file=?6, info_hash=?7, magnet=?8, updated_at=?9,
                   handed_off_at = CASE WHEN ?2 = 'handed_off' THEN ?9 ELSE handed_off_at END
                 WHERE id = ?1",
                params![
                    d.id,
                    d.state.as_str(),
                    d.attempts,
                    d.last_error,
                    d.next_attempt_at,
                    d.torrent_file.as_ref().map(|p| p.to_string_lossy().into_owned()),
                    d.info_hash,
                    d.magnet,
                    now
                ],
            )?;
            Ok(())
        })
    }

    pub fn delete_download(&self, id: i64) -> Result<()> {
        self.store.write(|tx| {
            tx.execute("DELETE FROM torrent_download WHERE id = ?1", [id])?;
            Ok(())
        })
    }

    /// Retention: handed-off/cancelled rows older than 30 days.
    pub fn prune_downloads(&self, now: i64) -> Result<usize> {
        self.store.write(|tx| {
            Ok(tx.execute(
                "DELETE FROM torrent_download WHERE state IN ('handed_off','cancelled') AND updated_at < ?1",
                [now - 30 * 86_400],
            )?)
        })
    }

    pub fn handed_off_hashes(&self) -> Result<Vec<String>> {
        self.store.read(|c| {
            let mut st = c.prepare(
                "SELECT info_hash FROM torrent_download WHERE state = 'handed_off' AND info_hash IS NOT NULL",
            )?;
            Ok(st.query_map([], |r| r.get::<_, String>(0))?.filter_map(|r| r.ok()).collect())
        })
    }

    // ---- the removed auto-downloader (13) -------------------------------------------------

    /// Rules of the removed auto-downloader, read once to turn them into Torrent preferences
    /// (#165). The `autodl_*` tables stay for one release, then a later migration drops them.
    pub fn legacy_rules(&self) -> Result<Vec<LegacyRule>> {
        self.store.read(|c| {
            let mut st = c.prepare(
                "SELECT enabled, media_id, destination, profile_id, release_groups, resolutions, episode_type,
                   additional_terms, exclude_terms, min_seeders, min_size, max_size, custom_episode_offset,
                   providers FROM autodl_rule ORDER BY id",
            )?;
            let rows = st.query_map([], |r| {
                let s = |i: usize| r.get::<_, String>(i);
                Ok(LegacyRule {
                    enabled: r.get(0)?,
                    media_id: MediaId(r.get(1)?),
                    destination: s(2)?,
                    profile_id: r.get(3)?,
                    release_groups: from_json(&s(4)?),
                    resolutions: from_json(&s(5)?),
                    selected_episodes: s(6)? == "selected",
                    additional_terms: from_json(&s(7)?),
                    exclude_terms: from_json(&s(8)?),
                    min_seeders: r.get(9)?,
                    min_size: s(10)?,
                    max_size: s(11)?,
                    custom_episode_offset: r.get(12)?,
                    providers: from_json(&s(13)?),
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Profiles of the removed auto-downloader (see [`Self::legacy_rules`]).
    pub fn legacy_profiles(&self) -> Result<Vec<LegacyProfile>> {
        self.store.read(|c| {
            let mut st = c.prepare(
                "SELECT id, name, global, release_groups, resolutions, conditions, minimum_score, min_seeders,
                   min_size, max_size, delay_minutes FROM autodl_profile ORDER BY id",
            )?;
            let rows = st.query_map([], |r| {
                let s = |i: usize| r.get::<_, String>(i);
                Ok(LegacyProfile {
                    id: r.get(0)?,
                    name: s(1)?,
                    global: r.get(2)?,
                    release_groups: from_json(&s(3)?),
                    resolutions: from_json(&s(4)?),
                    conditions: from_json(&s(5)?),
                    minimum_score: r.get(6)?,
                    min_seeders: r.get(7)?,
                    min_size: s(8)?,
                    max_size: s(9)?,
                    delay_minutes: r.get(10)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// The one-time notice about rules that became Torrent preferences (#165), if not dismissed.
    pub fn rules_notice(&self) -> Option<RulesNotice> {
        let s = self.store.kv_get(RULES_NOTICE_KEY).ok().flatten()?;
        serde_json::from_str(&s).ok()
    }

    pub fn set_rules_notice(&self, n: Option<&RulesNotice>) -> Result<()> {
        match n {
            Some(n) => self.store.kv_set(RULES_NOTICE_KEY, &json(n)),
            None => self.store.kv_set(RULES_NOTICE_KEY, ""),
        }
    }

    // ---- automatic downloads (8.11) -------------------------------------------------------

    /// Releases waiting for a better one, soonest first. Rows whose item no longer parses
    /// are skipped.
    pub fn waiting(&self) -> Result<Vec<Waiting>> {
        self.store.read(|c| {
            let mut st = c.prepare(
                "SELECT id, media_id, episode_low, episode_high, item_json, rank_prefer, rank_seeders,
                   created_at, due_at FROM auto_waiting ORDER BY due_at, id",
            )?;
            let rows = st.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, u32>(1)?,
                    (r.get::<_, u32>(2)?, r.get::<_, u32>(3)?),
                    r.get::<_, String>(4)?,
                    Rank {
                        prefer: r.get(5)?,
                        values: Vec::new(),
                        seeders: r.get(6)?,
                    },
                    r.get::<_, i64>(7)?,
                    r.get::<_, i64>(8)?,
                ))
            })?;
            let mut out = Vec::new();
            for row in rows {
                let (id, media, episode, item, rank, created_at, due_at) = row?;
                if let Ok(item) = serde_json::from_str(&item) {
                    out.push(Waiting {
                        id,
                        media_id: MediaId(media),
                        episode,
                        item,
                        rank,
                        created_at,
                        due_at,
                    });
                }
            }
            Ok(out)
        })
    }

    /// Insert (id 0; replaces a row for the same episode) or update the release of a waiting
    /// row, keeping its due time. Returns the id.
    pub fn save_waiting(&self, w: &Waiting) -> Result<i64> {
        let item = json(&w.item);
        self.store.write(|tx| {
            if w.id == 0 {
                tx.execute(
                    "INSERT INTO auto_waiting(media_id, episode_low, episode_high, item_json, rank_prefer,
                       rank_seeders, created_at, due_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
                     ON CONFLICT(media_id, episode_low, episode_high) DO UPDATE SET
                       item_json = excluded.item_json, rank_prefer = excluded.rank_prefer,
                       rank_seeders = excluded.rank_seeders",
                    params![
                        w.media_id.0,
                        w.episode.0,
                        w.episode.1,
                        item,
                        w.rank.prefer,
                        w.rank.seeders,
                        w.created_at,
                        w.due_at
                    ],
                )?;
                Ok(tx.query_row(
                    "SELECT id FROM auto_waiting WHERE media_id=?1 AND episode_low=?2 AND episode_high=?3",
                    params![w.media_id.0, w.episode.0, w.episode.1],
                    |r| r.get(0),
                )?)
            } else {
                tx.execute(
                    "UPDATE auto_waiting SET item_json=?2, rank_prefer=?3, rank_seeders=?4 WHERE id=?1",
                    params![w.id, item, w.rank.prefer, w.rank.seeders],
                )?;
                Ok(w.id)
            }
        })
    }

    pub fn delete_waiting(&self, id: i64) -> Result<()> {
        self.store.write(|tx| {
            tx.execute("DELETE FROM auto_waiting WHERE id = ?1", [id])?;
            Ok(())
        })
    }

    pub fn last_check(&self) -> Option<CheckSummary> {
        let s = self.store.kv_get(LAST_CHECK_KEY).ok().flatten()?;
        serde_json::from_str(&s).ok()
    }

    pub fn set_last_check(&self, s: &CheckSummary) -> Result<()> {
        self.store.kv_set(LAST_CHECK_KEY, &json(s))
    }

    // ---- per-anime prefs ----------------------------------------------------------------

    pub fn anime_prefs(&self, id: MediaId) -> Result<AnimePrefs> {
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT search_title, use_first_synonym FROM torrent_anime_pref WHERE media_id = ?1",
                [id.0],
                |r| {
                    Ok(AnimePrefs {
                        search_title: r.get(0)?,
                        use_first_synonym: r.get(1)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
        })
    }

    pub fn all_anime_prefs(&self) -> Result<Vec<(MediaId, AnimePrefs)>> {
        self.store.read(|c| {
            let mut st = c.prepare(
                "SELECT media_id, search_title, use_first_synonym FROM torrent_anime_pref",
            )?;
            let rows = st.query_map([], |r| {
                Ok((
                    MediaId(r.get(0)?),
                    AnimePrefs {
                        search_title: r.get(1)?,
                        use_first_synonym: r.get(2)?,
                    },
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn set_anime_prefs(&self, id: MediaId, p: &AnimePrefs) -> Result<()> {
        self.store.write(|tx| {
            tx.execute(
                "INSERT INTO torrent_anime_pref(media_id, search_title, use_first_synonym) VALUES (?1,?2,?3)
                 ON CONFLICT(media_id) DO UPDATE SET search_title=excluded.search_title,
                   use_first_synonym=excluded.use_first_synonym",
                params![id.0, p.search_title, p.use_first_synonym],
            )?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::default_filters;

    fn db() -> TorrentDb {
        TorrentDb::open(Store::open_in_memory().unwrap()).unwrap()
    }

    #[test]
    fn waiting_round_trips() {
        let db = db();
        let it = crate::model::ExaminedItem {
            item: crate::model::TorrentItem {
                key: "k".into(),
                title: "[G] Show - 03".into(),
                ..Default::default()
            },
            parsed: Default::default(),
            media_id: Some(MediaId(9)),
            episode: Some((3, 3)),
            category: crate::model::TorrentCategory::Anime,
            new_episode: true,
            state: crate::model::ItemState::Selected,
            trace: Vec::new(),
            decision: None,
        };
        let w = Waiting {
            id: 0,
            media_id: MediaId(9),
            episode: (3, 3),
            item: it.clone(),
            rank: Rank {
                prefer: 1,
                values: Vec::new(),
                seeders: None,
            },
            created_at: 10,
            due_at: 100,
        };
        let id = db.save_waiting(&w).unwrap();
        // A second insert for the same episode replaces the release, not the due time.
        let again = db
            .save_waiting(&Waiting {
                due_at: 999,
                rank: Rank {
                    prefer: 2,
                    values: Vec::new(),
                    seeders: Some(4),
                },
                ..w.clone()
            })
            .unwrap();
        assert_eq!(id, again);
        let stored = db.waiting().unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!((stored[0].due_at, stored[0].rank.prefer), (100, 2));
        assert_eq!(stored[0].item, it);
        db.delete_waiting(id).unwrap();
        assert!(db.waiting().unwrap().is_empty());

        assert_eq!(db.last_check(), None);
        let summary = CheckSummary {
            at: 5,
            downloaded: vec!["A · 1".into()],
            ..Default::default()
        };
        db.set_last_check(&summary).unwrap();
        assert_eq!(db.last_check(), Some(summary));
    }

    /// #194: the filter tables are rebuilt for the Rank action without losing conditions or
    /// scopes, and only the unchanged high-resolution preset becomes a Rank filter.
    #[test]
    fn migration_4_converts_the_resolution_preset() {
        let store = Store::open_in_memory().unwrap();
        store
            .write(|tx| {
                for sql in &MIGRATIONS[..3] {
                    tx.execute_batch(sql)?;
                }
                tx.execute(
                    "INSERT INTO kv(key, value) VALUES (?1, '3')
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    [VERSION_KEY],
                )?;
                tx.execute_batch(
                    "INSERT INTO torrent_filter(id, position, name, enabled, action, match_mode, option)
                     VALUES (1, 0, 'Prefer high-resolution files', 1, 'prefer', 'any', 'default'),
                            (2, 1, 'Prefer high-resolution files', 1, 'prefer', 'any', 'default'),
                            (3, 2, 'Discard dropped', 1, 'discard', 'all', 'hide');
                     INSERT INTO torrent_filter_condition(filter_id, position, element, operator, value)
                     VALUES (1, 0, 'episode_video_resolution', 'equals', '1080p'),
                            (2, 0, 'episode_video_resolution', 'equals', '720p'),
                            (3, 0, 'user_status', 'equals', '4');
                     INSERT INTO torrent_filter_anime(filter_id, media_id) VALUES (3, 7);",
                )?;
                Ok(())
            })
            .unwrap();
        let db = TorrentDb::open(store).unwrap();
        let f = db.filters().unwrap();
        assert_eq!(f.len(), 3);
        assert_eq!(f[0].action, FilterAction::Rank);
        assert!(f[0].conditions.is_empty());
        assert_eq!(f[0].rank, RankBy::default());
        // Edited (720p): stays a Prefer filter.
        assert_eq!(f[1].action, FilterAction::Prefer);
        assert_eq!(f[1].conditions[0].value, "720p");
        assert_eq!(
            (f[2].option, f[2].anime_ids.clone()),
            (DiscardOption::Hide, vec![MediaId(7)])
        );
        assert_eq!(f[2].conditions.len(), 1);

        // The rebuilt children still cascade, and the new columns round-trip.
        let mut rank = f[0].clone();
        rank.rank = RankBy {
            element: Element::Seeders,
            order: RankOrder::Lower,
        };
        let stored = db.replace_filters(&[rank.clone(), f[2].clone()]).unwrap();
        assert_eq!(stored[0].rank, rank.rank);
        assert_eq!(stored[1].anime_ids, vec![MediaId(7)]);
        let orphans: i64 = db
            .store()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT (SELECT count(*) FROM torrent_filter_condition WHERE filter_id NOT IN
                       (SELECT id FROM torrent_filter))
                     + (SELECT count(*) FROM torrent_filter_anime WHERE filter_id NOT IN
                       (SELECT id FROM torrent_filter))",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(orphans, 0);
    }

    /// #285: held jobs are stored held, block duplicates, are never due and survive a restart;
    /// jobs waiting for their client are deferred and woken together.
    #[test]
    fn held_and_client_waiting_downloads() {
        let db = db();
        let req = |n: u32| DownloadRequest {
            title: format!("t{n}"),
            link: format!("https://x/{n}"),
            info_hash: Some(format!("h{n}")),
            client: ClientKind::QBittorrent,
            ..Default::default()
        };
        let held = DownloadRequest {
            state: DownloadState::Held,
            ..req(1)
        };
        let id = db.enqueue_download(&held, 10).unwrap().unwrap();
        assert_eq!(db.download(id).unwrap().unwrap().state, DownloadState::Held);
        assert!(db.enqueue_download(&req(1), 11).unwrap().is_none());
        assert!(db.next_download(10).unwrap().is_none());
        assert_eq!(db.next_download_due().unwrap(), None);
        let reopened = TorrentDb::open(db.store().clone()).unwrap();
        assert_eq!(
            reopened.download(id).unwrap().unwrap().state,
            DownloadState::Held
        );
        assert_eq!(db.start_held_downloads(12).unwrap(), 1);
        assert_eq!(db.next_download(12).unwrap().unwrap().id, id);

        // Deferred together; a later retry time stays; woken together, but not the one
        // retrying after a real error.
        let other = db.enqueue_download(&req(2), 12).unwrap().unwrap();
        let mut failing = db.download(other).unwrap().unwrap();
        failing.last_error = Some("HTTP 503".into());
        failing.next_attempt_at = Some(500);
        db.update_download(&failing, 12).unwrap();
        db.defer_client_jobs(ClientKind::QBittorrent, 42).unwrap();
        db.defer_client_jobs(ClientKind::Transmission, 900).unwrap();
        assert!(db.next_download(41).unwrap().is_none());
        assert_eq!(db.next_download_due().unwrap(), Some(42));
        assert_eq!(
            db.download(other).unwrap().unwrap().next_attempt_at,
            Some(500)
        );
        assert_eq!(db.client_job_count(ClientKind::QBittorrent).unwrap(), 2);
        assert_eq!(db.wake_client_jobs(ClientKind::QBittorrent, 20).unwrap(), 1);
        assert_eq!(db.next_download(20).unwrap().unwrap().id, id);
    }

    #[test]
    fn round_trips() {
        let db = db();
        let mut f = default_filters();
        f[0].anime_ids = vec![MediaId(5), MediaId(3)];
        let stored = db.replace_filters(&f).unwrap();
        assert_eq!(stored.len(), 6);
        assert!(
            stored
                .iter()
                .zip(&f)
                .all(|(a, b)| a.conditions == b.conditions && a.anime_ids == b.anime_ids)
        );

        let e = |t: &str| ArchiveEntry {
            id: 0,
            title: t.into(),
            info_hash: Some("ABC".into()),
            media_id: None,
            episode: None,
            source_id: None,
            reason: "downloaded".into(),
            created_at: 1,
        };
        db.archive_add(&[e("a"), e("b"), e("c"), e("a")], 2)
            .unwrap();
        let titles: Vec<String> = db.archive().unwrap().into_iter().map(|e| e.title).collect();
        assert_eq!(titles, ["c", "b"]);
        assert!(db.archive_set().unwrap().hashes.contains("abc"));

        let req = DownloadRequest {
            title: "t".into(),
            link: "https://x/1".into(),
            info_hash: Some("h".into()),
            media_id: Some(MediaId(7)),
            add_to_list: true,
            ..Default::default()
        };
        let id = db.enqueue_download(&req, 10).unwrap().unwrap();
        assert!(db.enqueue_download(&req, 11).unwrap().is_none());
        let mut d = db.next_download(10).unwrap().unwrap();
        assert_eq!(d.id, id);
        d.state = DownloadState::Fetching;
        db.update_download(&d, 12).unwrap();
        // Restart resets in-flight jobs.
        let db2 = TorrentDb::open(db.store().clone()).unwrap();
        // Restart keeps "Add to my list (Planning)" with the job (#8).
        let reopened = db2.download(id).unwrap().unwrap();
        assert_eq!(reopened.state, DownloadState::Queued);
        assert!(reopened.add_to_list);
        assert_eq!(reopened.media_id, Some(MediaId(7)));

        // The removed auto-downloader's rows are still readable for the migration (#165).
        db.store()
            .write(|tx| {
                tx.execute(
                    "INSERT INTO autodl_profile(id, name, global, resolutions, conditions, delay_minutes)
                     VALUES (3, 'p', 1, '[\"1080p\"]', '[{\"term\":\"HEVC\",\"action\":\"block\"}]', 20)",
                    [],
                )?;
                tx.execute(
                    "INSERT INTO autodl_rule(media_id, destination, profile_id, release_groups, episode_type,
                       comparison_title, created_at, updated_at)
                     VALUES (7, 'D:/x', 3, '[\"G\"]', 'selected', 'x', 1, 1)",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        let rules = db.legacy_rules().unwrap();
        assert_eq!(rules.len(), 1);
        assert!(rules[0].enabled && rules[0].selected_episodes);
        assert_eq!(rules[0].release_groups, ["G"]);
        assert_eq!(rules[0].profile_id, Some(3));
        let profiles = db.legacy_profiles().unwrap();
        assert_eq!(profiles[0].conditions[0].term, "HEVC");
        assert_eq!(profiles[0].conditions[0].action, "block");
        assert_eq!(profiles[0].delay_minutes, 20);

        assert!(db.rules_notice().is_none());
        let notice = RulesNotice {
            converted: vec!["x".into()],
            ..Default::default()
        };
        db.set_rules_notice(Some(&notice)).unwrap();
        assert_eq!(db.rules_notice(), Some(notice));
        db.set_rules_notice(None).unwrap();
        assert!(db.rules_notice().is_none());

        assert_eq!(db.notify_new(&["k".into()], 1).unwrap(), ["k"]);
        assert!(db.notify_new(&["k".into()], 2).unwrap().is_empty());

        let mut s = db.settings();
        s.automatic.enabled = true;
        db.save_settings(&s).unwrap();
        assert!(db.settings().automatic.enabled);

        db.put_snapshot(&Snapshot {
            source_id: "nyaa".into(),
            query_key: String::new(),
            fetched_at: 5,
            items: vec![RawItem {
                title: "a".into(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .unwrap();
        assert_eq!(db.snapshot("nyaa", "").unwrap().unwrap().items.len(), 1);
        for i in 0..35 {
            db.put_snapshot(&Snapshot {
                source_id: "nyaa".into(),
                query_key: format!("q:{i}"),
                fetched_at: i,
                ..Default::default()
            })
            .unwrap();
        }
        assert_eq!(db.snapshot_stats(true).unwrap().0, MAX_QUERY_SNAPSHOTS);
        assert!(db.snapshot("nyaa", "").unwrap().is_some());
        assert!(db.sources().unwrap().iter().any(|s| s.id == "nyaa"));
        db.set_anime_prefs(
            MediaId(1),
            &AnimePrefs {
                search_title: "x".into(),
                use_first_synonym: true,
            },
        )
        .unwrap();
        assert!(db.anime_prefs(MediaId(1)).unwrap().use_first_synonym);
    }

    /// A preset saved while AnimeTosho still lived on `feed.animetosho.org` follows the move.
    #[test]
    fn saved_sources_follow_moved_hosts() {
        let db = db();
        let mut at = crate::feed::builtin_sources()
            .into_iter()
            .find(|s| s.id == "animetosho")
            .unwrap();
        at.enabled = true;
        at.latest_url = "https://feed.animetosho.org/rss2?only_tor=1".into();
        at.search_url = Some("https://feed.animetosho.org/rss2?only_tor=1&q=%title%".into());
        db.save_source(&at).unwrap();
        let at = db.source("animetosho").unwrap().unwrap();
        assert!(at.enabled);
        assert_eq!(at.latest_url, "https://animetosho.org/feed/rss2?only_tor=1");
        assert_eq!(
            at.search_url.as_deref(),
            Some("https://animetosho.org/feed/rss2?only_tor=1&q=%title%")
        );
    }
}
