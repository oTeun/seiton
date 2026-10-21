//! Ordered schema migrations. Each runs in its own transaction; the applied version lives in
//! `schema_version`. Never edit a released migration: append a new one.

use crate::error::{Result, StoreError};
use rusqlite::Connection;

#[derive(Clone, Copy, Debug)]
pub struct Migration {
    pub version: u32,
    pub name: &'static str,
    pub sql: &'static str,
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
];

pub fn latest_version() -> u32 {
    MIGRATIONS.last().map_or(0, |m| m.version)
}

/// Current applied version (0 for a fresh database).
pub fn current_version(conn: &Connection) -> Result<u32> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_version (
             version INTEGER NOT NULL,
             name TEXT NOT NULL,
             applied_at INTEGER NOT NULL DEFAULT (strftime('%s','now'))
         );",
    )?;
    let v: Option<u32> =
        conn.query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))?;
    Ok(v.unwrap_or(0))
}

/// Apply every migration newer than the database. Refuses databases from a newer build.
pub fn run(conn: &mut Connection, migrations: &[Migration]) -> Result<u32> {
    let current = current_version(conn)?;
    let latest = migrations.last().map_or(0, |m| m.version);
    if current > latest {
        return Err(StoreError::NewerSchema {
            found: current,
            supported: latest,
        });
    }
    for w in migrations.windows(2) {
        if w[0].version >= w[1].version {
            return Err(StoreError::Migration("migrations out of order".into()));
        }
    }
    for m in migrations.iter().filter(|m| m.version > current) {
        let tx = conn.transaction()?;
        tx.execute_batch(m.sql)
            .map_err(|e| StoreError::Migration(format!("{} ({}): {e}", m.version, m.name)))?;
        tx.execute(
            "INSERT INTO schema_version(version, name) VALUES (?1, ?2)",
            (m.version, m.name),
        )?;
        tx.commit()?;
        tracing::info!(version = m.version, name = m.name, "applied migration");
    }
    current_version(conn)
}
