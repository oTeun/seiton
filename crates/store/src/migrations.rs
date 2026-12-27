//! Ordered schema migrations (#295). Each runs in its own immediate transaction; applied
//! versions live in `schema_version`, keyed by `(scope, version)` since store migration 6.
//! Never edit a released migration: append a new one.
//!
//! Other crates (such as `seiton-torrent`) own their SQL and pass a named [`MigrationSet`] to
//! [`crate::Store::migrate`]. A set that previously tracked its version in `kv` can supply
//! `legacy_kv_key`: the runner adopts that version into `schema_version` atomically once (when
//! `schema_version` has no rows for `scope` yet) and keeps the `kv` key updated in the same
//! transaction as each subsequent migration, so an older build that still reads the `kv` key
//! sees the current version instead of re-running already-applied migrations.

use crate::db::opt;
use crate::error::{Result, StoreError};
use rusqlite::{Connection, Transaction, TransactionBehavior};

/// Scope name for `seiton-store`'s own core tables.
pub const STORE_SCOPE: &str = "store";

#[derive(Clone, Copy, Debug)]
pub struct Migration {
    pub version: u32,
    pub name: &'static str,
    pub sql: &'static str,
}

/// A named, ordered migration set registered with the shared runner.
#[derive(Clone, Copy, Debug)]
pub struct MigrationSet<'a> {
    /// Unique identifier stored in `schema_version.scope` (e.g. `"store"`, `"torrent"`).
    pub scope: &'a str,
    /// Migrations in strictly increasing `version` order (starting at >= 1).
    pub migrations: &'a [Migration],
    /// Optional legacy `kv` key that held this scope's version before it moved to
    /// `schema_version`. Adopted atomically once when `schema_version` has no rows for `scope`,
    /// and kept in step on every later migration for downgrade safety.
    pub legacy_kv_key: Option<&'a str>,
}

impl<'a> MigrationSet<'a> {
    pub const fn new(scope: &'a str, migrations: &'a [Migration]) -> Self {
        Self {
            scope,
            migrations,
            legacy_kv_key: None,
        }
    }

    pub const fn with_legacy_kv_key(mut self, key: &'a str) -> Self {
        self.legacy_kv_key = Some(key);
        self
    }

    pub fn latest_version(&self) -> u32 {
        self.migrations.last().map_or(0, |m| m.version)
    }
}

pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "initial",
        sql: include_str!("sql/001_initial.sql"),
    },
    Migration {
        version: 2,
        name: "library_index",
        sql: include_str!("sql/002_library_index.sql"),
    },
    Migration {
        version: 3,
        name: "queue_base_progress",
        sql: include_str!("sql/003_queue_base_progress.sql"),
    },
    Migration {
        version: 4,
        name: "queue_failed_permanently",
        sql: include_str!("sql/004_queue_failed_permanently.sql"),
    },
    Migration {
        version: 5,
        name: "episode_position",
        sql: include_str!("sql/005_episode_position.sql"),
    },
    Migration {
        version: 6,
        name: "schema_version_scopes",
        sql: include_str!("sql/006_schema_version_scopes.sql"),
    },
    Migration {
        version: 7,
        name: "first_episode",
        sql: include_str!("sql/007_first_episode.sql"),
    },
];

pub const STORE_MIGRATIONS: MigrationSet<'static> = MigrationSet::new(STORE_SCOPE, MIGRATIONS);

pub fn latest_version() -> u32 {
    STORE_MIGRATIONS.latest_version()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SchemaVersionLayout {
    /// Table has not been created yet (brand new database).
    Missing,
    /// Pre-v6 layout: `(version, name, applied_at)`, implicitly `scope = 'store'`.
    Legacy,
    /// v6+ layout: `(version, name, applied_at, scope)`.
    Scoped,
}

fn schema_version_layout(conn: &Connection) -> Result<SchemaVersionLayout> {
    let mut stmt = conn.prepare("PRAGMA table_info(schema_version)")?;
    let cols: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<_>>()?;
    if cols.is_empty() {
        Ok(SchemaVersionLayout::Missing)
    } else if cols.iter().any(|c| c == "scope") {
        Ok(SchemaVersionLayout::Scoped)
    } else {
        Ok(SchemaVersionLayout::Legacy)
    }
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool> {
    let found: Option<i64> = opt(conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [name],
        |r| r.get(0),
    ))?;
    Ok(found.is_some())
}

fn read_legacy_kv(conn: &Connection, key: &str) -> Result<Option<u32>> {
    if !table_exists(conn, "kv")? {
        return Ok(None);
    }
    let raw: Option<String> =
        opt(conn.query_row("SELECT value FROM kv WHERE key = ?1", [key], |r| r.get(0)))?;
    match raw {
        None => Ok(None),
        Some(s) => {
            let v = s.trim().parse::<u32>().map_err(|_| {
                StoreError::Migration(format!("invalid legacy schema version in kv.{key}: {s:?}"))
            })?;
            Ok(Some(v))
        }
    }
}

fn write_legacy_kv(tx: &Transaction<'_>, key: &str, version: u32) -> Result<()> {
    tx.execute(
        "INSERT INTO kv(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (key, version.to_string()),
    )?;
    Ok(())
}

/// Ensure `schema_version` exists inside a write transaction.
///
/// For `store`, creates the pre-v6 layout when missing so store migration 6's `ALTER TABLE`
/// produces the exact same schema on fresh and upgraded databases alike. For any other scope
/// running standalone (e.g. tests on a bare connection), creates the scoped layout directly.
fn ensure_schema_version_table(tx: &Transaction<'_>, scope: &str) -> Result<()> {
    if schema_version_layout(tx)? != SchemaVersionLayout::Missing {
        return Ok(());
    }
    if scope == STORE_SCOPE {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_version (
                 version INTEGER NOT NULL,
                 name TEXT NOT NULL,
                 applied_at INTEGER NOT NULL DEFAULT (strftime('%s','now'))
             );",
        )?;
    } else {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_version (
                 version INTEGER NOT NULL,
                 name TEXT NOT NULL,
                 applied_at INTEGER NOT NULL DEFAULT (strftime('%s','now')),
                 scope TEXT NOT NULL DEFAULT 'store'
             );
             CREATE UNIQUE INDEX IF NOT EXISTS schema_version_scope_version_idx
                 ON schema_version(scope, version);",
        )?;
    }
    Ok(())
}

fn record_migration(tx: &Transaction<'_>, scope: &str, version: u32, name: &str) -> Result<()> {
    match schema_version_layout(tx)? {
        SchemaVersionLayout::Scoped => {
            tx.execute(
                "INSERT INTO schema_version(scope, version, name) VALUES (?1, ?2, ?3)",
                (scope, version, name),
            )?;
        }
        SchemaVersionLayout::Legacy => {
            debug_assert_eq!(scope, STORE_SCOPE);
            tx.execute(
                "INSERT INTO schema_version(version, name) VALUES (?1, ?2)",
                (version, name),
            )?;
        }
        SchemaVersionLayout::Missing => {
            return Err(StoreError::Migration(
                "schema_version table missing while recording migration".into(),
            ));
        }
    }
    Ok(())
}

fn validate_order(migrations: &[Migration]) -> Result<()> {
    if migrations.iter().any(|m| m.version == 0) {
        return Err(StoreError::Migration(
            "migration version must be >= 1".into(),
        ));
    }
    for w in migrations.windows(2) {
        if w[0].version >= w[1].version {
            return Err(StoreError::Migration("migrations out of order".into()));
        }
    }
    Ok(())
}

/// Current applied version for `store` (0 for a fresh database). Read-only.
pub fn current_version(conn: &Connection) -> Result<u32> {
    current_version_for(conn, STORE_SCOPE)
}

/// Current applied version for `scope` (0 when none have been recorded yet). Read-only.
pub fn current_version_for(conn: &Connection, scope: &str) -> Result<u32> {
    match schema_version_layout(conn)? {
        SchemaVersionLayout::Missing => Ok(0),
        SchemaVersionLayout::Legacy => {
            if scope != STORE_SCOPE {
                return Ok(0);
            }
            let v: Option<u32> =
                conn.query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))?;
            Ok(v.unwrap_or(0))
        }
        SchemaVersionLayout::Scoped => {
            let v: Option<u32> = conn.query_row(
                "SELECT MAX(version) FROM schema_version WHERE scope = ?1",
                [scope],
                |r| r.get(0),
            )?;
            Ok(v.unwrap_or(0))
        }
    }
}

/// Current version for `set`, falling back to `legacy_kv_key` when `schema_version` has no
/// rows for `set.scope` yet. Read-only; used to decide whether a pre-migration backup is needed.
pub(crate) fn effective_current_version(conn: &Connection, set: &MigrationSet<'_>) -> Result<u32> {
    let recorded = current_version_for(conn, set.scope)?;
    if recorded > 0 {
        return Ok(recorded);
    }
    if let Some(key) = set.legacy_kv_key
        && let Some(v) = read_legacy_kv(conn, key)?
    {
        return Ok(v);
    }
    Ok(0)
}

/// Read the current version for `set`, atomically adopting `legacy_kv_key` into `schema_version`
/// once if `schema_version` has no rows for `set.scope` yet.
fn resolve_or_adopt_current(
    conn: &mut Connection,
    set: &MigrationSet<'_>,
    latest: u32,
) -> Result<u32> {
    let recorded = current_version_for(conn, set.scope)?;
    if recorded > 0 {
        return Ok(recorded);
    }
    let Some(key) = set.legacy_kv_key else {
        return Ok(0);
    };

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let recorded = current_version_for(&tx, set.scope)?;
    if recorded > 0 {
        tx.commit()?;
        return Ok(recorded);
    }
    let Some(legacy) = read_legacy_kv(&tx, key)? else {
        return Ok(0);
    };
    if legacy == 0 {
        return Ok(0);
    }
    if legacy > latest {
        return Err(StoreError::NewerSchema {
            found: legacy,
            supported: latest,
        });
    }
    ensure_schema_version_table(&tx, set.scope)?;
    let mut max_recorded = 0;
    for m in set.migrations.iter().filter(|m| m.version <= legacy) {
        record_migration(&tx, set.scope, m.version, m.name)?;
        max_recorded = m.version;
    }
    if max_recorded < legacy {
        record_migration(&tx, set.scope, legacy, "legacy_import")?;
    }
    tx.commit()?;
    tracing::info!(
        scope = set.scope,
        version = legacy,
        key,
        "adopted legacy schema version into schema_version"
    );
    Ok(legacy)
}

/// Apply every `store` migration newer than the database. Refuses databases from a newer build.
pub fn run(conn: &mut Connection, migrations: &[Migration]) -> Result<u32> {
    run_set(conn, &MigrationSet::new(STORE_SCOPE, migrations))
}

/// Apply every migration in `set` newer than the database. Refuses databases from a newer build.
pub fn run_set(conn: &mut Connection, set: &MigrationSet<'_>) -> Result<u32> {
    if set.scope.trim().is_empty() {
        return Err(StoreError::Migration(
            "migration scope must not be empty".into(),
        ));
    }
    validate_order(set.migrations)?;
    if set.scope != STORE_SCOPE && schema_version_layout(conn)? == SchemaVersionLayout::Legacy {
        return Err(StoreError::Migration(format!(
            "cannot run '{}' migrations before store migration 6 adds schema_version.scope",
            set.scope
        )));
    }

    let latest = set.latest_version();
    let current = resolve_or_adopt_current(conn, set, latest)?;
    if current > latest {
        return Err(StoreError::NewerSchema {
            found: current,
            supported: latest,
        });
    }

    for m in set.migrations.iter().filter(|m| m.version > current) {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_schema_version_table(&tx, set.scope)?;
        tx.execute_batch(m.sql).map_err(|e| {
            StoreError::Migration(format!("{} {} ({}): {e}", set.scope, m.version, m.name))
        })?;
        record_migration(&tx, set.scope, m.version, m.name)?;
        if let Some(key) = set.legacy_kv_key {
            write_legacy_kv(&tx, key, m.version)?;
        }
        tx.commit()?;
        tracing::info!(
            scope = set.scope,
            version = m.version,
            name = m.name,
            "applied migration"
        );
    }
    current_version_for(conn, set.scope)
}
