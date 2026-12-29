//! Persistence (section 4.1) on the shared SQLite [`Store`]. The torrent tables are owned by
//! this crate and run through `seiton-store`'s shared migration runner under scope `"torrent"`
//! (#295), keeping the legacy `kv` key `torrent.schema_version` in step for older builds.

use crate::download::{DownloadOrigin, DownloadRequest, DownloadState, FileSelection};
use crate::feed::{upgrade_builtin_url, upgrade_feed_url};
use crate::filter::{
    Condition, DiscardOption, Element, Filter, FilterAction, MatchMode, Operator, RankBy, RankOrder,
};
use crate::follow::{EpisodeState, FILM_GIVE_UP_SECS, Show, Tracked};
use crate::model::{FeedSource, MediaId, RawItem, SourceKind};
use crate::prefs::{LegacyProfile, LegacyRule};
use crate::settings::{ClientKind, TorrentSettings};
use rusqlite::{OptionalExtension, Row, params};
use seiton_store::migrations::{Migration, MigrationSet};
use seiton_store::{Result, Store};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

pub const MIGRATION_SCOPE: &str = "torrent";
const VERSION_KEY: &str = "torrent.schema_version";

pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "torrents",
        sql: include_str!("sql/001_torrents.sql"),
    },
    Migration {
        version: 2,
        name: "download_add_to_list",
        sql: include_str!("sql/002_download_add_to_list.sql"),
    },
    Migration {
        version: 3,
        name: "automatic_waiting",
        sql: include_str!("sql/003_automatic_waiting.sql"),
    },
    Migration {
        version: 4,
        name: "rank_filters",
        sql: include_str!("sql/004_rank_filters.sql"),
    },
    Migration {
        version: 5,
        name: "builtin_torrents",
        sql: include_str!("sql/005_builtin_torrents.sql"),
    },
    Migration {
        version: 6,
        name: "builtin_media",
        sql: include_str!("sql/006_builtin_media.sql"),
    },
    Migration {
        version: 7,
        name: "schedule_downloads",
        sql: include_str!("sql/007_schedule_downloads.sql"),
    },
    Migration {
        version: 8,
        name: "download_episodes",
        sql: include_str!("sql/008_download_episodes.sql"),
    },
    Migration {
        version: 9,
        name: "torrent_files_cache",
        sql: include_str!("sql/009_torrent_files_cache.sql"),
    },
    Migration {
        version: 10,
        name: "preload",
        sql: include_str!("sql/010_preload.sql"),
    },
];

pub const MIGRATION_SET: MigrationSet<'static> =
    MigrationSet::new(MIGRATION_SCOPE, MIGRATIONS).with_legacy_kv_key(VERSION_KEY);
const SETTINGS_KEY: &str = "torrent.settings";
const BUILTIN_PORT_KEY: &str = "torrent.builtin_port";
/// The notice shown once after the auto-downloader's rules became Torrent preferences (#165).
const RULES_NOTICE_KEY: &str = "torrent.rules_notice";
/// Most search snapshots kept (LRU by fetch time).
pub const MAX_QUERY_SNAPSHOTS: usize = 30;
/// Most `.torrent` file lists kept (LRU by fetch time; ~2 KiB each, ~1 MiB typical ceiling).
pub const MAX_TORRENT_FILES_CACHE: usize = 500;
/// How long a download that is done with stays listed at least.
const KEEP_SECS: i64 = 30 * 86_400;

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
    /// Names of the filters that no longer decide what downloads (#438).
    pub dropped: Vec<String>,
}

/// Per-anime search preferences (MEDIA-13).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimePrefs {
    /// Search title override (empty = default).
    pub search_title: String,
    pub use_first_synonym: bool,
}

/// What a preloaded torrent is for (#415).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preload {
    pub episode: u32,
    /// Downloaded without another search once the episode is asked for.
    pub release: crate::search::TorrentPreview,
}

/// A torrent of the built-in client (15.6, #361), without its `.torrent` bytes: those are read
/// only to load it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuiltinTorrent {
    /// Lowercase hex.
    pub hash: String,
    pub name: String,
    pub magnet: Option<String>,
    /// The anime it was downloaded for, when that is known.
    pub media_id: Option<MediaId>,
    /// The `.torrent` is stored: the files are known.
    pub has_metadata: bool,
    /// The download's destination.
    pub folder: PathBuf,
    /// Where the files go: `folder`, or a batch's own folder below it. Empty without metadata.
    pub output: PathBuf,
    /// File indices.
    pub unwanted: Vec<u32>,
    /// Files that were on disk before they were wanted: not cleaned up with the broken ones.
    pub existing: Vec<u32>,
    /// Full paths of the files that are not complete.
    pub unfinished: Vec<String>,
    /// Paused by the user, or done seeding.
    pub paused: bool,
    pub error: Option<String>,
    pub size: u64,
    pub have: u64,
    /// For the seed ratio, over all sessions until it was reached.
    pub uploaded: u64,
    pub added_at: i64,
    pub done_at: Option<i64>,
    /// Not a download, only the first half of an episode that may be watched next.
    pub preload: Option<Preload>,
}

impl BuiltinTorrent {
    /// A preload stops here: the rest comes when the episode is played.
    pub fn half_done(&self) -> bool {
        self.size > 0 && self.have.saturating_mul(2) >= self.size
    }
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
        self.store.migrate(&MIGRATION_SET)?;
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
                    latest_url: r.get(3)?,
                    search_url: r.get(4)?,
                    enabled: r.get(5)?,
                    builtin: r.get(6)?,
                    position: r.get(7)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let mut out = crate::feed::builtin_sources();
        for mut s in stored {
            let preset = out.iter_mut().find(|b| b.id == s.id);
            s.builtin |= preset.is_some();
            // Sources saved before a host moved (#5) follow it.
            let upgrade = if preset.is_some() {
                upgrade_builtin_url
            } else {
                upgrade_feed_url
            };
            s.latest_url = upgrade(&s.latest_url);
            s.search_url = s.search_url.map(|u| upgrade(&u));
            match preset {
                Some(b) => *b = s,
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

    /// Size of the stored searches.
    pub fn snapshot_bytes(&self) -> Result<u64> {
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT COALESCE(SUM(LENGTH(items_json)),0) FROM torrent_feed_snapshot",
                [],
                |r| r.get(0),
            )?)
        })
    }

    pub fn clear_snapshots(&self) -> Result<usize> {
        self.store
            .write(|tx| Ok(tx.execute("DELETE FROM torrent_feed_snapshot", [])?))
    }

    // ---- cached .torrent file lists -----------------------------------------------------

    /// Cached files of a `.torrent` by lowercase info hash (immutable once fetched).
    pub fn cached_torrent_files(
        &self,
        info_hash: &str,
    ) -> Result<Option<Vec<crate::magnet::TorrentFileEntry>>> {
        let hash = info_hash.to_ascii_lowercase();
        let raw: Option<String> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT files_json FROM torrent_files_cache WHERE info_hash = ?1",
                [&hash],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
    }

    /// Store a `.torrent`'s file list by lowercase info hash, pruning oldest entries past
    /// [`MAX_TORRENT_FILES_CACHE`].
    pub fn put_torrent_files_cache(
        &self,
        info_hash: &str,
        files: &[crate::magnet::TorrentFileEntry],
        now: i64,
    ) -> Result<()> {
        let hash = info_hash.to_ascii_lowercase();
        let encoded = json(&files);
        self.store.write(|tx| {
            tx.execute(
                "INSERT INTO torrent_files_cache(info_hash, files_json, fetched_at)
                 VALUES(?1,?2,?3)
                 ON CONFLICT(info_hash) DO UPDATE SET
                   files_json = excluded.files_json,
                   fetched_at = excluded.fetched_at",
                params![hash, encoded, now],
            )?;
            tx.execute(
                "DELETE FROM torrent_files_cache WHERE rowid NOT IN (
                   SELECT rowid FROM torrent_files_cache
                   ORDER BY fetched_at DESC LIMIT ?1)",
                [MAX_TORRENT_FILES_CACHE as i64],
            )?;
            Ok(())
        })
    }

    /// Bytes of cached `.torrent` file lists.
    pub fn torrent_files_cache_bytes(&self) -> Result<u64> {
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT COALESCE(SUM(LENGTH(files_json)),0) FROM torrent_files_cache",
                [],
                |r| r.get(0),
            )?)
        })
    }

    pub fn clear_torrent_files_cache(&self) -> Result<usize> {
        self.store
            .write(|tx| Ok(tx.execute("DELETE FROM torrent_files_cache", [])?))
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
            episodes: r
                .get::<_, Option<String>>(25)?
                .and_then(|s| serde_json::from_str::<Vec<u32>>(&s).ok())
                .unwrap_or_default(),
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
            added_by_seiton: r.get(26)?,
        })
    }

    // `rule_id` and `autodl_item_id` (columns 2 and 3) belonged to the removed auto-downloader.
    const DL_COLS: &'static str = "id, origin, rule_id, autodl_item_id, title, link, magnet, info_hash, info_link,
        source_id, media_id, episode_low, episode_high, file_selection, destination, client, state, attempts,
        last_error, next_attempt_at, torrent_file, created_at, updated_at, assign_folder, add_to_list, episodes,
        added_by_seiton";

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
            let episodes_json = (!d.episodes.is_empty()).then(|| json(&d.episodes));
            tx.execute(
                "INSERT INTO torrent_download(origin, title, link, magnet, info_hash,
                   info_link, source_id, media_id, episode_low, episode_high, file_selection, destination, client,
                   state, attempts, created_at, updated_at, assign_folder, add_to_list, episodes, added_by_seiton)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?17,0,?14,?14,?15,?16,?18,?19)",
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
                    state.as_str(),
                    episodes_json,
                    d.added_by_seiton,
                ],
            )?;
            Ok(Some(tx.last_insert_rowid()))
        })
    }

    /// Insert a download row unconditionally (called after [`crate::download::plan_download`]).
    pub fn insert_download(&self, d: &DownloadRequest, now: i64) -> Result<i64> {
        let state = if d.state == DownloadState::Held {
            DownloadState::Held
        } else {
            DownloadState::Queued
        };
        let episodes_json = (!d.episodes.is_empty()).then(|| json(&d.episodes));
        self.store.write(|tx| {
            tx.execute(
                "INSERT INTO torrent_download(origin, title, link, magnet, info_hash,
                   info_link, source_id, media_id, episode_low, episode_high, file_selection, destination, client,
                   state, attempts, created_at, updated_at, assign_folder, add_to_list, episodes, added_by_seiton)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?17,0,?14,?14,?15,?16,?18,?19)",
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
                    state.as_str(),
                    episodes_json,
                    d.added_by_seiton,
                ],
            )?;
            Ok(tx.last_insert_rowid())
        })
    }

    /// Queue a replaced torrent to be removed from `client` once it answers and confirms the
    /// torrent is unfinished. Stored in SQLite so offline clients and restarts do not lose it.
    pub fn add_pending_removal(&self, client: ClientKind, info_hash: &str) -> Result<()> {
        let hash = info_hash.to_ascii_lowercase();
        if hash.is_empty() {
            return Ok(());
        }
        self.store.write(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO torrent_pending_removal(client, info_hash) VALUES (?1, ?2)",
                params![client.as_str(), hash],
            )?;
            Ok(())
        })
    }

    /// Pending client removals, optionally filtered to one client.
    pub fn pending_removals(
        &self,
        client: Option<ClientKind>,
    ) -> Result<Vec<(ClientKind, String)>> {
        self.store.read(|c| match client {
            Some(kind) => {
                let mut st = c.prepare(
                    "SELECT client, info_hash FROM torrent_pending_removal WHERE client = ?1",
                )?;
                let rows = st.query_map([kind.as_str()], |r| {
                    Ok((
                        ClientKind::parse(&r.get::<_, String>(0)?),
                        r.get::<_, String>(1)?,
                    ))
                })?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            }
            None => {
                let mut st = c.prepare("SELECT client, info_hash FROM torrent_pending_removal")?;
                let rows = st.query_map([], |r| {
                    Ok((
                        ClientKind::parse(&r.get::<_, String>(0)?),
                        r.get::<_, String>(1)?,
                    ))
                })?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            }
        })
    }

    /// Drop a pending removal once the torrent is removed, finished, gone, or used by another job.
    pub fn remove_pending_removal(&self, client: ClientKind, info_hash: &str) -> Result<()> {
        let hash = info_hash.to_ascii_lowercase();
        self.store.write(|tx| {
            tx.execute(
                "DELETE FROM torrent_pending_removal WHERE client = ?1 AND info_hash = ?2",
                params![client.as_str(), hash],
            )?;
            Ok(())
        })
    }

    /// Cancel a non-finished download row (used when replacing it after the new one is saved).
    pub fn cancel_replaced_download(&self, id: i64, now: i64) -> Result<bool> {
        self.store.write(|tx| {
            Ok(tx.execute(
                "UPDATE torrent_download SET state = 'cancelled', next_attempt_at = NULL, updated_at = ?2
                 WHERE id = ?1 AND state NOT IN ('cancelled', 'done')",
                params![id, now],
            )? > 0)
        })
    }

    /// Save the discovered episodes of an existing download without touching its state.
    pub fn update_download_episodes(&self, id: i64, d: &DownloadRequest, now: i64) -> Result<()> {
        let episodes_json = (!d.episodes.is_empty()).then(|| json(&d.episodes));
        self.store.write(|tx| {
            tx.execute(
                "UPDATE torrent_download SET episode_low = ?2, episode_high = ?3, episodes = ?4, updated_at = ?5
                 WHERE id = ?1",
                params![
                    id,
                    d.episode.map(|e| e.0),
                    d.episode.map(|e| e.1),
                    episodes_json,
                    now,
                ],
            )?;
            Ok(())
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

    /// Move waiting downloads (`queued`, `held`) that no client has yet to `client`, clearing
    /// any retry time that waited for the old client. Returns how many changed.
    pub fn move_waiting_downloads(&self, client: ClientKind, now: i64) -> Result<usize> {
        self.store.write(|tx| {
            Ok(tx.execute(
                "UPDATE torrent_download
                 SET client = ?1, next_attempt_at = NULL, updated_at = ?2
                 WHERE state IN ('queued', 'held') AND client != ?1",
                params![client.as_str(), now],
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

    /// The queued jobs of `client` that wait because of `error` are due at `now`. Returns how many.
    pub fn retry_client_jobs(&self, client: ClientKind, error: &str, now: i64) -> Result<usize> {
        self.store.write(|tx| {
            Ok(tx.execute(
                "UPDATE torrent_download SET next_attempt_at = ?3, last_error = NULL
                 WHERE client = ?1 AND state = 'queued' AND last_error = ?2",
                params![client.as_str(), error, now],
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
        self.store.write(|tx| Self::write_download(tx, d, now))
    }

    /// [`Self::update_download`], but only while the row is still in state `from` (and, when
    /// `from` is `Queued`, still on `from_client`). `false`: somebody changed it since, and it
    /// was left alone.
    pub fn update_download_from(
        &self,
        d: &DownloadRequest,
        from: DownloadState,
        from_client: ClientKind,
        now: i64,
    ) -> Result<bool> {
        self.store.write(|tx| {
            let same = tx.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM torrent_download
                    WHERE id = ?1 AND state = ?2 AND (?2 != 'queued' OR client = ?3)
                )",
                params![d.id, from.as_str(), from_client.as_str()],
                |r| r.get(0),
            )?;
            if same {
                Self::write_download(tx, d, now)?;
            }
            Ok(same)
        })
    }

    fn write_download(c: &rusqlite::Connection, d: &DownloadRequest, now: i64) -> Result<()> {
        let episodes_json = (!d.episodes.is_empty()).then(|| json(&d.episodes));
        c.execute(
            "UPDATE torrent_download SET client=?2, state=?3, attempts=?4, last_error=?5,
                   next_attempt_at=?6, torrent_file=?7, info_hash=?8, magnet=?9, updated_at=?10,
                   episode_low=?11, episode_high=?12, episodes=?13, added_by_seiton=?14,
                   handed_off_at = CASE WHEN ?3 = 'handed_off' THEN ?10 ELSE handed_off_at END
                 WHERE id = ?1",
            params![
                d.id,
                d.client.as_str(),
                d.state.as_str(),
                d.attempts,
                d.last_error,
                d.next_attempt_at,
                d.torrent_file
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned()),
                d.info_hash,
                d.magnet,
                now,
                d.episode.map(|e| e.0),
                d.episode.map(|e| e.1),
                episodes_json,
                d.added_by_seiton,
            ],
        )?;
        Ok(())
    }

    pub fn delete_download(&self, id: i64) -> Result<()> {
        self.store.write(|tx| {
            tx.execute("DELETE FROM torrent_download WHERE id = ?1", [id])?;
            Ok(())
        })
    }

    /// Retention: after 30 days a download goes when it was cancelled, when another application
    /// has it, or when the built-in client no longer does. [`Self::prune_client_downloads`]
    /// covers the other clients.
    pub fn prune_downloads(&self, now: i64) -> Result<usize> {
        self.store.write(|tx| {
            Ok(tx.execute(
                "DELETE FROM torrent_download WHERE updated_at < ?1 AND (state = 'cancelled'
                   OR (state IN ('handed_off','done') AND (client = 'external'
                     OR (client = 'builtin' AND (info_hash IS NULL
                       OR lower(info_hash) NOT IN (SELECT hash FROM builtin_torrent))))))",
                [now - KEEP_SECS],
            )?)
        })
    }

    /// Retention for a client that said which torrents it has: the other downloads it once got
    /// go after 30 days.
    pub fn prune_client_downloads(
        &self,
        client: ClientKind,
        has: &[&str],
        now: i64,
    ) -> Result<usize> {
        let has: HashSet<String> = has.iter().map(|h| h.to_lowercase()).collect();
        let old = self.store.read(|c| {
            let mut st = c.prepare(
                "SELECT id, info_hash FROM torrent_download
                 WHERE client = ?1 AND state IN ('handed_off','done') AND updated_at < ?2",
            )?;
            let row = |r: &Row<'_>| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?));
            let rows = st.query_map(params![client.as_str(), now - KEEP_SECS], row)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let gone: Vec<i64> = old
            .into_iter()
            .filter(|(_, hash)| {
                let hash = hash.as_ref().map(|h| h.to_lowercase());
                !hash.is_some_and(|h| has.contains(&h))
            })
            .map(|(id, _)| id)
            .collect();
        if gone.is_empty() {
            return Ok(0);
        }
        self.store.write(|tx| {
            for id in &gone {
                tx.execute("DELETE FROM torrent_download WHERE id = ?1", [id])?;
            }
            Ok(gone.len())
        })
    }

    // ---- the built-in client (15.6, #361) -------------------------------------------------

    const BT_COLS: &'static str =
        "hash, name, magnet, torrent IS NOT NULL, folder, output, unwanted,
       existing, unfinished, paused, error, size, have, uploaded, added_at, done_at, media_id,
       preload";

    fn builtin_row(r: &Row<'_>) -> rusqlite::Result<BuiltinTorrent> {
        let list = |i: usize| r.get::<_, String>(i);
        let bytes = |i: usize| r.get::<_, i64>(i).map(|n| n.max(0) as u64);
        Ok(BuiltinTorrent {
            hash: r.get(0)?,
            name: r.get(1)?,
            magnet: r.get(2)?,
            has_metadata: r.get(3)?,
            folder: PathBuf::from(r.get::<_, String>(4)?),
            output: PathBuf::from(r.get::<_, String>(5)?),
            unwanted: from_json(&list(6)?),
            existing: from_json(&list(7)?),
            unfinished: from_json(&list(8)?),
            paused: r.get(9)?,
            error: r.get(10)?,
            size: bytes(11)?,
            have: bytes(12)?,
            uploaded: bytes(13)?,
            added_at: r.get(14)?,
            done_at: r.get(15)?,
            media_id: r.get::<_, Option<u32>>(16)?.map(MediaId),
            preload: r
                .get::<_, Option<String>>(17)?
                .and_then(|s| serde_json::from_str(&s).ok()),
        })
    }

    /// In the order they were added.
    pub fn builtin_torrents(&self) -> Result<Vec<BuiltinTorrent>> {
        self.store.read(|c| {
            let mut st = c.prepare(&format!(
                "SELECT {} FROM builtin_torrent ORDER BY added_at, rowid",
                Self::BT_COLS
            ))?;
            let rows = st.query_map([], Self::builtin_row)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    pub fn builtin_torrent(&self, hash: &str) -> Result<Option<BuiltinTorrent>> {
        self.store.read(|c| Self::read_builtin(c, hash))
    }

    fn read_builtin(c: &rusqlite::Connection, hash: &str) -> Result<Option<BuiltinTorrent>> {
        let sql = format!(
            "SELECT {} FROM builtin_torrent WHERE hash = ?1",
            Self::BT_COLS
        );
        Ok(c.query_row(&sql, [hash], Self::builtin_row).optional()?)
    }

    pub fn builtin_torrent_file(&self, hash: &str) -> Result<Option<Vec<u8>>> {
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT torrent FROM builtin_torrent WHERE hash = ?1",
                [hash],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
        })
    }

    /// A magnet's metadata arrived: its `.torrent`, and in the same transaction what follows from
    /// it. `false`: the row is not `before` any more and was left alone.
    pub fn set_builtin_torrent_file(
        &self,
        bytes: &[u8],
        before: &BuiltinTorrent,
        after: &BuiltinTorrent,
    ) -> Result<bool> {
        self.store.write(|tx| {
            if Self::read_builtin(tx, &before.hash)?.as_ref() != Some(before) {
                return Ok(false);
            }
            Self::write_builtin(tx, after)?;
            tx.execute(
                "UPDATE builtin_torrent SET torrent = ?2 WHERE hash = ?1",
                params![before.hash, bytes],
            )?;
            Ok(true)
        })
    }

    /// A new torrent, replacing the row of an earlier one with the same hash.
    pub fn add_builtin_torrent(&self, t: &BuiltinTorrent, torrent: Option<&[u8]>) -> Result<()> {
        self.store.write(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO builtin_torrent(hash, name, torrent, folder, added_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    t.hash,
                    t.name,
                    torrent,
                    t.folder.to_string_lossy(),
                    t.added_at
                ],
            )?;
            Self::write_builtin(tx, t)
        })
    }

    /// Change a torrent in one transaction: the user and the engine both edit the rows, and
    /// neither may undo the other's change. `None`: it is not there (any more).
    pub fn edit_builtin_torrent(
        &self,
        hash: &str,
        edit: impl FnOnce(&mut BuiltinTorrent),
    ) -> Result<Option<BuiltinTorrent>> {
        self.store.write(|tx| {
            let Some(mut t) = Self::read_builtin(tx, hash)? else {
                return Ok(None);
            };
            edit(&mut t);
            Self::write_builtin(tx, &t)?;
            Ok(Some(t))
        })
    }

    fn write_builtin(c: &rusqlite::Connection, t: &BuiltinTorrent) -> Result<()> {
        c.execute(
            "UPDATE builtin_torrent SET name=?2, magnet=?3, folder=?4, output=?5, unwanted=?6,
               existing=?7, unfinished=?8, paused=?9, error=?10, size=?11, have=?12, uploaded=?13,
               done_at=?14, media_id=?15, preload=?16, added_at=?17
             WHERE hash = ?1",
            params![
                t.hash,
                t.name,
                t.magnet,
                t.folder.to_string_lossy(),
                t.output.to_string_lossy(),
                json(&t.unwanted),
                json(&t.existing),
                json(&t.unfinished),
                t.paused,
                t.error,
                t.size as i64,
                t.have as i64,
                t.uploaded as i64,
                t.done_at,
                t.media_id.map(|m| m.0),
                t.preload.as_ref().map(json),
                t.added_at,
            ],
        )?;
        Ok(())
    }

    /// A download for a torrent the client has already.
    pub fn adopt_builtin_torrent(&self, t: &BuiltinTorrent) -> Result<()> {
        let state = match t.done_at {
            Some(_) => DownloadState::Done,
            None => DownloadState::HandedOff,
        };
        self.store.write(|tx| {
            tx.execute(
                "INSERT INTO torrent_download(origin, title, link, info_hash, media_id,
                   destination, client, state, created_at, updated_at, handed_off_at)
                 VALUES (?1,?2,'',?3,?4,?5,?6,?7,?8,?8,?8)",
                params![
                    DownloadOrigin::Adopted.as_str(),
                    t.name,
                    t.hash,
                    t.media_id.map(|m| m.0),
                    t.folder.to_string_lossy(),
                    ClientKind::Builtin.as_str(),
                    state.as_str(),
                    t.added_at,
                ],
            )?;
            Ok(())
        })
    }

    pub fn delete_builtin_torrent(&self, hash: &str) -> Result<()> {
        self.store.write(|tx| {
            tx.execute("DELETE FROM builtin_torrent WHERE hash = ?1", [hash])?;
            Ok(())
        })
    }

    /// The port the built-in client picked, used again so a router rule keeps working.
    pub fn builtin_port(&self) -> Option<u16> {
        self.store.kv_get(BUILTIN_PORT_KEY).ok()??.parse().ok()
    }

    pub fn set_builtin_port(&self, port: u16) -> Result<()> {
        self.store.kv_set(BUILTIN_PORT_KEY, &port.to_string())
    }

    /// Queue rows whose torrent the built-in client has completely are done. Returns how many
    /// changed; safe to call at any time, whichever of the two finished first.
    pub fn finish_builtin_downloads(&self, now: i64) -> Result<usize> {
        self.store.write(|tx| {
            Ok(tx.execute(
                "UPDATE torrent_download SET state = 'done', updated_at = ?1
                 WHERE client = 'builtin' AND state = 'handed_off' AND lower(info_hash) IN
                   (SELECT hash FROM builtin_torrent WHERE done_at IS NOT NULL)",
                [now],
            )?)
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
                   min_size, max_size FROM autodl_profile ORDER BY id",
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

    // ---- downloads from the Schedule (#438) -------------------------------------------------

    /// What each show has of its own.
    pub fn shows(&self) -> Result<HashMap<MediaId, Show>> {
        self.store.read(|c| {
            let mut st =
                c.prepare("SELECT media_id, since, wishes, downloads FROM torrent_show")?;
            let rows = st.query_map([], |r| {
                let wishes: String = r.get(2)?;
                Ok((
                    MediaId(r.get(0)?),
                    Show {
                        since: r.get(1)?,
                        wishes: serde_json::from_str(&wishes).unwrap_or_default(),
                        downloads: r.get(3)?,
                    },
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn save_shows<'a>(
        &self,
        shows: impl IntoIterator<Item = (&'a MediaId, &'a Show)>,
    ) -> Result<()> {
        self.store.write(|tx| {
            for (id, s) in shows {
                tx.execute(
                    "INSERT INTO torrent_show(media_id, since, wishes, downloads)
                     VALUES (?1,?2,?3,?4)
                     ON CONFLICT(media_id) DO UPDATE SET since=excluded.since,
                       wishes=excluded.wishes, downloads=excluded.downloads",
                    params![id.0, s.since, json(&s.wishes), s.downloads],
                )?;
            }
            Ok(())
        })
    }

    /// How far the search for each episode is.
    pub fn tracked(&self) -> Result<HashMap<(MediaId, u32), Tracked>> {
        self.store.read(|c| {
            let mut st =
                c.prepare("SELECT media_id, episode, state, next_at FROM torrent_episode")?;
            let rows = st.query_map([], |r| {
                let state: String = r.get(2)?;
                Ok((
                    (MediaId(r.get(0)?), r.get(1)?),
                    Tracked {
                        state: EpisodeState::parse(&state),
                        next_at: r.get(3)?,
                    },
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn track(
        &self,
        id: MediaId,
        (first, last): (u32, u32),
        t: Tracked,
        now: i64,
    ) -> Result<()> {
        let eps: Vec<u32> = (first..=last).collect();
        self.track_episodes(id, &eps, t, now)
    }

    pub fn track_episodes(
        &self,
        id: MediaId,
        episodes: &[u32],
        t: Tracked,
        now: i64,
    ) -> Result<()> {
        if episodes.is_empty() {
            return Ok(());
        }
        self.store.write(|tx| {
            let mut insert = tx.prepare(
                "INSERT INTO torrent_episode(media_id, episode, state, next_at, updated_at)
                 VALUES (?1,?2,?3,?4,?5)
                 ON CONFLICT(media_id, episode) DO UPDATE SET state=excluded.state,
                   next_at=excluded.next_at, updated_at=excluded.updated_at",
            )?;
            for &episode in episodes {
                insert.execute(params![id.0, episode, t.state.as_str(), t.next_at, now])?;
            }
            Ok(())
        })
    }

    /// The wishes of a show changed, or those of every show: what did not fit may fit now.
    pub fn search_again(&self, id: Option<MediaId>) -> Result<()> {
        self.store.write(|tx| {
            tx.execute(
                "DELETE FROM torrent_episode WHERE state = 'choose' AND (?1 IS NULL OR media_id = ?1)",
                [id.map(|id| id.0)],
            )?;
            Ok(())
        })
    }

    /// Retention: how the search went is kept for as long as a film is looked for, and two
    /// months more. Without it what was taken would download again.
    pub fn prune_tracked(&self, now: i64) -> Result<()> {
        self.store.write(|tx| {
            tx.execute(
                "DELETE FROM torrent_episode WHERE updated_at < ?1",
                [now - FILM_GIVE_UP_SECS - 60 * 86_400],
            )?;
            Ok(())
        })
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
    fn shows_and_their_episodes_round_trip() {
        let db = db();
        let (a, b) = (MediaId(9), MediaId(10));
        let show = Show {
            since: Some(5),
            wishes: crate::pick::Wishes {
                groups: vec!["Judas".into()],
                quality: "1080p".into(),
                ..Default::default()
            },
            downloads: false,
        };
        db.save_shows([(&a, &show), (&b, &Show::default())])
            .unwrap();
        let shows = db.shows().unwrap();
        assert_eq!((&shows[&a], &shows[&b]), (&show, &Show::default()));
        // A legacy offset_hours value in the table is ignored on read and unaffected on write.
        db.store()
            .write(|tx| {
                tx.execute(
                    "UPDATE torrent_show SET offset_hours = -6 WHERE media_id = ?1",
                    [a.0],
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(&db.shows().unwrap()[&a], &show);

        let track = |state| Tracked { state, next_at: 7 };
        db.track(a, (3, 3), track(EpisodeState::Searching), 1)
            .unwrap();
        db.track(a, (3, 3), track(EpisodeState::Choose), 2).unwrap();
        db.track(b, (1, 1), track(EpisodeState::Choose), 2).unwrap();
        db.track(b, (2, 2), track(EpisodeState::Taken), 2).unwrap();
        assert_eq!(db.tracked().unwrap()[&(a, 3)], track(EpisodeState::Choose));
        // What did not fit is looked for again; what was taken stays taken for longer than
        // anything is looked for.
        db.search_again(Some(a)).unwrap();
        assert_eq!(db.tracked().unwrap().len(), 2);
        db.search_again(None).unwrap();
        db.prune_tracked(2 + 425 * 86_400).unwrap();
        assert_eq!(db.tracked().unwrap()[&(b, 2)], track(EpisodeState::Taken));
        db.prune_tracked(3 + 425 * 86_400).unwrap();
        assert!(db.tracked().unwrap().is_empty());
    }

    /// #194: the filter tables are rebuilt for the Rank action without losing conditions or
    /// scopes, and only the unchanged high-resolution preset becomes a Rank filter.
    #[test]
    fn migration_4_converts_the_resolution_preset() {
        let store = Store::open_in_memory().unwrap();
        store
            .write(|tx| {
                for m in &MIGRATIONS[..3] {
                    tx.execute_batch(m.sql)?;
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

    /// After 30 days a download goes once nothing has its torrent any more; one that failed or
    /// waits stays.
    #[test]
    fn downloads_whose_torrent_is_gone_are_pruned() {
        use ClientKind::{Builtin, External, QBittorrent};
        use DownloadState::{Cancelled, Failed, HandedOff, Held};
        let db = db();
        let add = |n: u32, client, state| {
            let req = DownloadRequest {
                title: format!("t{n}"),
                link: format!("https://x/{n}"),
                info_hash: Some(format!("H{n}")),
                client,
                ..Default::default()
            };
            let id = db.enqueue_download(&req, 0).unwrap().unwrap();
            let mut d = db.download(id).unwrap().unwrap();
            d.state = state;
            db.update_download(&d, 0).unwrap();
        };
        for (n, client, state) in [
            (1, External, HandedOff),
            (2, Builtin, HandedOff),
            (3, QBittorrent, HandedOff),
            (4, QBittorrent, HandedOff),
            (5, QBittorrent, Cancelled),
            (6, QBittorrent, Failed),
            (7, QBittorrent, Held),
        ] {
            add(n, client, state);
        }
        let left = || -> Vec<String> {
            db.downloads()
                .unwrap()
                .into_iter()
                .map(|d| d.title)
                .collect()
        };
        assert_eq!(db.prune_downloads(KEEP_SECS).unwrap(), 0);
        assert_eq!(
            db.prune_client_downloads(QBittorrent, &[], KEEP_SECS)
                .unwrap(),
            0
        );
        let later = KEEP_SECS + 1;
        db.prune_downloads(later).unwrap();
        assert_eq!(left(), ["t3", "t4", "t6", "t7"]);
        db.prune_client_downloads(QBittorrent, &["h3"], later)
            .unwrap();
        assert_eq!(left(), ["t3", "t6", "t7"]);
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

        // Moving waiting downloads updates only queued/held jobs from other clients and clears
        // their retry time; active/finished jobs keep their client.
        let held_id = db
            .enqueue_download(
                &DownloadRequest {
                    state: DownloadState::Held,
                    ..req(3)
                },
                20,
            )
            .unwrap()
            .unwrap();
        let fetching_id = db.enqueue_download(&req(4), 20).unwrap().unwrap();
        let mut fetching = db.download(fetching_id).unwrap().unwrap();
        fetching.state = DownloadState::Fetching;
        db.update_download(&fetching, 20).unwrap();
        let awaiting_id = db.enqueue_download(&req(5), 20).unwrap().unwrap();
        let mut awaiting = db.download(awaiting_id).unwrap().unwrap();
        awaiting.state = DownloadState::AwaitingFiles;
        db.update_download(&awaiting, 20).unwrap();
        let handed_id = db.enqueue_download(&req(6), 20).unwrap().unwrap();
        let mut handed = db.download(handed_id).unwrap().unwrap();
        handed.state = DownloadState::HandedOff;
        db.update_download(&handed, 20).unwrap();

        assert_eq!(
            db.move_waiting_downloads(ClientKind::Builtin, 25).unwrap(),
            3
        );
        assert_eq!(
            db.move_waiting_downloads(ClientKind::Builtin, 26).unwrap(),
            0
        );
        for moved in [id, other, held_id] {
            let row = db.download(moved).unwrap().unwrap();
            assert_eq!(row.client, ClientKind::Builtin);
            assert_eq!(row.next_attempt_at, None);
        }
        for kept in [fetching_id, awaiting_id, handed_id] {
            assert_eq!(
                db.download(kept).unwrap().unwrap().client,
                ClientKind::QBittorrent
            );
        }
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

        assert!(db.rules_notice().is_none());
        let notice = RulesNotice {
            converted: vec!["x".into()],
            ..Default::default()
        };
        db.set_rules_notice(Some(&notice)).unwrap();
        assert_eq!(db.rules_notice(), Some(notice));
        db.set_rules_notice(None).unwrap();
        assert!(db.rules_notice().is_none());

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
        let kept = (0..35).filter(|i| db.snapshot("nyaa", &format!("q:{i}")).unwrap().is_some());
        assert_eq!(kept.count(), MAX_QUERY_SNAPSHOTS);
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
        assert_eq!(at.latest_url, "https://feed.animetosho.net/json");
        assert_eq!(
            at.search_url.as_deref(),
            Some("https://feed.animetosho.net/json?q=%title%")
        );
        // The user's own feed there stays RSS, with what it asks for.
        let own = FeedSource {
            id: "custom:1".into(),
            latest_url: "https://feed.animetosho.org/rss2?only_tor=1&aid=5".into(),
            search_url: None,
            builtin: false,
            ..at
        };
        db.save_source(&own).unwrap();
        let own = db.source("custom:1").unwrap().unwrap();
        assert_eq!(
            own.latest_url,
            "https://feed.animetosho.net/rss2?magnet_only=1&aid=5"
        );
        assert!(!own.builtin);
    }

    // ---- #295 shared migration runner + legacy kv adoption ---------------------------------

    /// Build a database on disk using today's `main` (pre-#295) code path: legacy `schema_version`
    /// without a `scope` column, store migrations `1..=store_ver`, and (if `torrent_ver > 0`)
    /// torrent migrations `1..=torrent_ver` tracked via `kv['torrent.schema_version']`.
    fn build_legacy_main_db(path: &std::path::Path, store_ver: usize, torrent_ver: usize) {
        let mut conn = rusqlite::Connection::open(path).unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_version (
                 version INTEGER NOT NULL,
                 name TEXT NOT NULL,
                 applied_at INTEGER NOT NULL DEFAULT (strftime('%s','now'))
             );",
        )
        .unwrap();
        for m in &seiton_store::migrations::MIGRATIONS[..store_ver] {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(m.sql).unwrap();
            tx.execute(
                "INSERT INTO schema_version(version, name) VALUES (?1, ?2)",
                (m.version, m.name),
            )
            .unwrap();
            tx.commit().unwrap();
        }
        // Seed a store row so we can verify store data survives the upgrade untouched.
        conn.execute(
            "INSERT INTO list_entry(anime_id, status, progress) VALUES (42, 'CURRENT', 7)",
            [],
        )
        .unwrap();

        for (i, m) in MIGRATIONS.iter().take(torrent_ver).enumerate() {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(m.sql).unwrap();
            tx.execute(
                "INSERT INTO kv(key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                (VERSION_KEY, (i + 1).to_string()),
            )
            .unwrap();
            tx.commit().unwrap();
        }

        // Seed realistic torrent rows valid at `torrent_ver`.
        if torrent_ver >= 1 {
            conn.execute_batch(
                "INSERT INTO torrent_source(id, name, kind, latest_url, enabled, builtin, position)
                 VALUES ('custom', 'My Feed', 'rss', 'https://example.invalid/rss', 1, 0, 9);
                 INSERT INTO torrent_download(origin, title, link, client, state, created_at, updated_at)
                 VALUES ('manual', '[Sub] Show - 01', 'https://example.invalid/1.torrent', 'qbittorrent', 'queued', 10, 10);
                 INSERT INTO torrent_filter(id, position, name, enabled, action, match_mode, option)
                 VALUES (1, 0, 'Prefer high-resolution files', 1, 'prefer', 'any', 'default'),
                        (2, 1, 'Keep my rule', 1, 'discard', 'all', 'hide');
                 INSERT INTO torrent_filter_condition(filter_id, position, element, operator, value)
                 VALUES (1, 0, 'episode_video_resolution', 'equals', '1080p'),
                        (2, 0, 'user_status', 'equals', '4');",
            )
            .unwrap();
        }
        if torrent_ver >= 2 {
            conn.execute("UPDATE torrent_download SET add_to_list = 1", [])
                .unwrap();
        }
        if torrent_ver >= 7 {
            conn.execute("INSERT INTO torrent_show(media_id) VALUES (42)", [])
                .unwrap();
        } else if torrent_ver >= 3 {
            conn.execute(
                "INSERT INTO auto_waiting(media_id, episode_low, episode_high, item_json, created_at, due_at)
                 VALUES (42, 8, 8, '{}', 100, 200)",
                [],
            )
            .unwrap();
        }
        if torrent_ver >= 4 {
            conn.execute(
                "INSERT INTO torrent_filter(id, position, name, enabled, action, match_mode, option, rank_element, rank_order)
                 VALUES (3, 2, 'Custom rank', 1, 'rank', 'all', 'default', 'episode_seeders', 'higher')",
                [],
            )
            .unwrap();
        }
        if torrent_ver >= 5 {
            conn.execute(
                "INSERT INTO builtin_torrent(hash, name, folder, added_at)
                 VALUES ('abcd', 'Show', '/anime', 10)",
                [],
            )
            .unwrap();
        }
        if torrent_ver >= 6 {
            conn.execute("UPDATE builtin_torrent SET media_id = 42", [])
                .unwrap();
        }
    }

    fn schema_rows(store: &Store, scope: &str) -> Vec<(u32, String)> {
        store
            .read(|c| {
                let mut st = c.prepare(
                    "SELECT version, name FROM schema_version WHERE scope = ?1 ORDER BY version",
                )?;
                let rows = st
                    .query_map([scope], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(rows)
            })
            .unwrap()
    }

    fn expected_torrent_rows() -> Vec<(u32, String)> {
        MIGRATIONS
            .iter()
            .map(|m| (m.version, m.name.to_string()))
            .collect()
    }

    #[test]
    fn fresh_database_uses_shared_schema_version_and_mirrors_kv() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("seiton.sqlite");
        let store = Store::open(&path).unwrap();
        let db = TorrentDb::open(store.clone()).unwrap();

        assert_eq!(
            store.schema_version().unwrap(),
            seiton_store::migrations::latest_version()
        );
        assert_eq!(
            store.schema_version_for(MIGRATION_SCOPE).unwrap(),
            MIGRATION_SET.latest_version()
        );
        assert_eq!(
            schema_rows(&store, MIGRATION_SCOPE),
            expected_torrent_rows()
        );
        assert_eq!(store.kv_get(VERSION_KEY).unwrap().as_deref(), Some("10"));
        // Fresh database creates no pre-migration backups.
        assert!(!seiton_store::backup_path(&path, 0).exists());
        assert!(!seiton_store::backup_path_for(&path, MIGRATION_SCOPE, 0).exists());

        // Re-opening is idempotent.
        drop(db);
        drop(store);
        let store = Store::open(&path).unwrap();
        let _db = TorrentDb::open(store.clone()).unwrap();
        assert_eq!(
            schema_rows(&store, MIGRATION_SCOPE),
            expected_torrent_rows()
        );
    }

    #[test]
    fn upgrade_from_main_with_no_torrent_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("seiton.sqlite");
        build_legacy_main_db(&path, 5, 0);

        let store = Store::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), 7);
        assert_eq!(store.schema_version_for(MIGRATION_SCOPE).unwrap(), 0);
        assert!(schema_rows(&store, MIGRATION_SCOPE).is_empty());
        assert_eq!(store.kv_get(VERSION_KEY).unwrap(), None);
        assert!(seiton_store::backup_path(&path, 5).is_file());

        let db = TorrentDb::open(store.clone()).unwrap();
        assert_eq!(store.schema_version_for(MIGRATION_SCOPE).unwrap(), 10);
        assert_eq!(
            schema_rows(&store, MIGRATION_SCOPE),
            expected_torrent_rows()
        );
        assert_eq!(store.kv_get(VERSION_KEY).unwrap().as_deref(), Some("10"));
        // Store data survived untouched.
        assert_eq!(
            store
                .get_entry(seiton_core::AnimeId(42))
                .unwrap()
                .unwrap()
                .progress,
            7
        );
        // No torrent backup was taken since torrent started from 0.
        assert!(!seiton_store::backup_path_for(&path, MIGRATION_SCOPE, 0).exists());
        assert!(db.sources().unwrap().iter().any(|s| s.id == "nyaa"));
    }

    #[test]
    fn upgrade_from_main_at_every_torrent_version() {
        for v in 1..=7 {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("seiton.sqlite");
            build_legacy_main_db(&path, 5, v);

            let store = Store::open(&path).unwrap();
            assert_eq!(store.schema_version().unwrap(), 7, "torrent v{v}");
            assert_eq!(
                store.schema_version_for(MIGRATION_SCOPE).unwrap(),
                0,
                "torrent v{v}: not adopted until torrent set runs"
            );
            assert!(
                seiton_store::backup_path(&path, 5).is_file(),
                "torrent v{v}"
            );

            let db = TorrentDb::open(store.clone()).unwrap();
            assert_eq!(
                store.schema_version_for(MIGRATION_SCOPE).unwrap(),
                10,
                "torrent v{v}"
            );
            assert_eq!(
                schema_rows(&store, MIGRATION_SCOPE),
                expected_torrent_rows(),
                "torrent v{v}"
            );
            assert_eq!(
                store.kv_get(VERSION_KEY).unwrap().as_deref(),
                Some("10"),
                "torrent v{v}"
            );

            // Backup created iff torrent actually had pending migrations (v < 10).
            let tor_bak = seiton_store::backup_path_for(&path, MIGRATION_SCOPE, v as u32);
            assert_eq!(tor_bak.is_file(), v < 10, "torrent v{v}");

            // Pre-existing user data survived without loss.
            assert_eq!(
                store
                    .get_entry(seiton_core::AnimeId(42))
                    .unwrap()
                    .unwrap()
                    .progress,
                7,
                "torrent v{v}"
            );
            assert!(
                db.source("custom").unwrap().is_some(),
                "torrent v{v}: custom source survived"
            );
            let dl = db.downloads().unwrap();
            assert_eq!(dl.len(), 1, "torrent v{v}: download survived");
            assert_eq!(dl[0].add_to_list, v >= 2, "torrent v{v}: add_to_list");

            // Migrations > v ran (none were skipped).
            let filters = db.filters().unwrap();
            if v <= 3 {
                // Migration 4 ran and converted the unchanged 1080p preset into a Rank filter.
                assert_eq!(filters[0].action, FilterAction::Rank, "torrent v{v}");
            } else {
                // Already at v4: migration 4 did NOT re-run; our v4 custom rank row survived.
                assert_eq!(filters.len(), 3, "torrent v{v}");
                assert_eq!(filters[2].action, FilterAction::Rank, "torrent v{v}");
                assert_eq!(filters[0].action, FilterAction::Prefer, "torrent v{v}");
            }
            // Migration 7: a show with a waiting release is on the Schedule since the day before.
            let shows = db.shows().unwrap();
            assert_eq!(shows.len(), usize::from(v >= 3), "torrent v{v}");
            let built_in = db.builtin_torrents().unwrap();
            assert_eq!(built_in.len(), usize::from(v >= 5), "torrent v{v}");
            if let Some(t) = built_in.first() {
                let media = (v >= 6).then_some(MediaId(42));
                assert_eq!((t.name.as_str(), t.media_id), ("Show", media));
            }

            // One-time adoption runs once: even if kv is later cleared, reopening never re-runs.
            store.kv_delete(VERSION_KEY).unwrap();
            let reopened = TorrentDb::open(store.clone()).unwrap();
            assert_eq!(
                reopened
                    .store()
                    .schema_version_for(MIGRATION_SCOPE)
                    .unwrap(),
                10,
                "torrent v{v}"
            );
            assert_eq!(
                schema_rows(&store, MIGRATION_SCOPE),
                expected_torrent_rows(),
                "torrent v{v}"
            );
        }
    }

    #[test]
    fn interrupted_migration_rolls_back_and_resumes_cleanly() {
        // Case A: interrupted after store v5 -> v6 committed, before TorrentDb ever opened.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("seiton.sqlite");
        build_legacy_main_db(&path, 5, 2);
        {
            let store = Store::open(&path).unwrap();
            assert_eq!(store.schema_version().unwrap(), 7);
            assert_eq!(store.schema_version_for(MIGRATION_SCOPE).unwrap(), 0);
            assert_eq!(store.kv_get(VERSION_KEY).unwrap().as_deref(), Some("2"));
        }
        // Restart: Store::open is a no-op, TorrentDb adopts v2 and applies v3 to v10.
        let store = Store::open(&path).unwrap();
        let db = TorrentDb::open(store.clone()).unwrap();
        assert_eq!(store.schema_version_for(MIGRATION_SCOPE).unwrap(), 10);
        assert_eq!(store.kv_get(VERSION_KEY).unwrap().as_deref(), Some("10"));
        assert_eq!(db.filters().unwrap()[0].action, FilterAction::Rank);

        // Case B: interrupted mid-migration on v3 (adoption of v2 committed, v3 fails partway).
        let dir2 = tempfile::tempdir().unwrap();
        let path2 = dir2.path().join("seiton.sqlite");
        build_legacy_main_db(&path2, 5, 2);
        let store2 = Store::open(&path2).unwrap();
        let failing_ms = [
            MIGRATIONS[0],
            MIGRATIONS[1],
            Migration {
                version: 3,
                name: "broken_waiting",
                sql: "CREATE TABLE partial_rollback_check(x INTEGER); NOT VALID SQL;",
            },
            MIGRATIONS[3],
            MIGRATIONS[4],
            MIGRATIONS[5],
            MIGRATIONS[6],
            MIGRATIONS[7],
            MIGRATIONS[8],
            MIGRATIONS[9],
        ];
        let failing_set =
            MigrationSet::new(MIGRATION_SCOPE, &failing_ms).with_legacy_kv_key(VERSION_KEY);
        assert!(matches!(
            store2.migrate(&failing_set),
            Err(seiton_store::StoreError::Migration(_))
        ));
        // Adoption recorded v1..=v2, while failed v3 rolled back completely (table, schema_version, kv).
        assert_eq!(store2.schema_version_for(MIGRATION_SCOPE).unwrap(), 2);
        assert_eq!(store2.kv_get(VERSION_KEY).unwrap().as_deref(), Some("2"));
        assert!(
            store2
                .read(|c| Ok(c.prepare("SELECT * FROM partial_rollback_check").is_err()))
                .unwrap()
        );
        // Resuming with the real TorrentDb applies only v3 to v10 without re-running v1..=v2.
        let db2 = TorrentDb::open(store2.clone()).unwrap();
        assert_eq!(store2.schema_version_for(MIGRATION_SCOPE).unwrap(), 10);
        assert_eq!(store2.kv_get(VERSION_KEY).unwrap().as_deref(), Some("10"));
        assert_eq!(
            schema_rows(&store2, MIGRATION_SCOPE),
            expected_torrent_rows()
        );
        assert_eq!(db2.filters().unwrap()[0].action, FilterAction::Rank);
    }

    #[test]
    fn downgrade_safety_for_old_store_and_old_torrent_runner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("seiton.sqlite");
        build_legacy_main_db(&path, 5, 6);
        let store = Store::open(&path).unwrap();
        let _db = TorrentDb::open(store.clone()).unwrap();

        // 1. An older Seiton build (main, store latest = 5) checks MAX(version) on schema_version
        //    and refuses the upgraded database cleanly instead of opening it.
        let old_store_max: u32 = store
            .read(|c| Ok(c.query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))?))
            .unwrap();
        assert!(old_store_max > 5);

        // 2. An older torrent runner reading kv['torrent.schema_version'] sees "10", newer than its
        //    own, instead of an old version it would migrate from.
        assert_eq!(store.kv_get(VERSION_KEY).unwrap().as_deref(), Some("10"));

        // 3. When a future torrent migration 11 runs, both schema_version and kv advance to 11,
        //    so both current TorrentDb::open and an older kv-reading build reject it as NewerSchema.
        let mut future_ms = MIGRATIONS.to_vec();
        future_ms.push(Migration {
            version: 11,
            name: "future_torrent_v11",
            sql: "CREATE TABLE torrent_v11_marker(x INTEGER);",
        });
        let future_set =
            MigrationSet::new(MIGRATION_SCOPE, &future_ms).with_legacy_kv_key(VERSION_KEY);
        assert_eq!(store.migrate(&future_set).unwrap(), 11);
        assert_eq!(store.kv_get(VERSION_KEY).unwrap().as_deref(), Some("11"));
        assert!(matches!(
            TorrentDb::open(store.clone()),
            Err(seiton_store::StoreError::NewerSchema {
                found: 11,
                supported: 10
            })
        ));
    }
}
