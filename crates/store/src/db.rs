//! The `Store` handle: one writer connection behind a mutex plus read-only connections (WAL).
//! Everything is synchronous; async callers wrap calls in `spawn_blocking`.

use crate::error::{Result, StoreError};
use crate::migrations;
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

const READERS: usize = 3;

struct Inner {
    path: Option<PathBuf>,
    writer: Mutex<Connection>,
    readers: Vec<Mutex<Connection>>,
    next_reader: AtomicUsize,
    /// See [`Store::metadata_version`].
    metadata_version: AtomicU64,
}

/// Cheap to clone; all clones share the same connections.
#[derive(Clone)]
pub struct Store {
    inner: Arc<Inner>,
}

fn lock(m: &Mutex<Connection>) -> Result<MutexGuard<'_, Connection>> {
    m.lock().map_err(|_| StoreError::Poisoned)
}

fn configure(conn: &Connection, wal: bool) -> Result<()> {
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    conn.pragma_update(None, "foreign_keys", true)?;
    if wal {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
    }
    Ok(())
}

/// `seiton.sqlite.v2.bak`: the copy kept before migrating a schema-2 database.
pub fn backup_path(db: &Path, version: u32) -> PathBuf {
    backup_path_for(db, migrations::STORE_SCOPE, version)
}

/// Pre-migration backup path for a named migration set (`seiton.sqlite.v2.bak` for `store`,
/// `seiton.sqlite.torrent-v3.bak` for `torrent`).
pub fn backup_path_for(db: &Path, scope: &str, version: u32) -> PathBuf {
    let mut name = db.file_name().unwrap_or_default().to_os_string();
    if scope == migrations::STORE_SCOPE {
        name.push(format!(".v{version}.bak"));
    } else {
        name.push(format!(".{scope}-v{version}.bak"));
    }
    db.with_file_name(name)
}

/// Write a consistent copy of `conn`'s database to `to` (which must not exist).
pub(crate) fn snapshot(conn: &Connection, to: &Path) -> Result<()> {
    conn.execute("VACUUM INTO ?1", [to.to_string_lossy()])?;
    Ok(())
}

/// Before migrating an existing database, keep it as [`backup_path_for`] so the build that
/// wrote it can still be restored. A failed backup is logged; it never blocks startup.
fn backup_before_migrating_set(conn: &Connection, path: &Path, set: &migrations::MigrationSet<'_>) {
    let current = match migrations::effective_current_version(conn, set) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(
                scope = set.scope,
                "schema version unreadable, no backup: {e}"
            );
            return;
        }
    };
    if current == 0 || current >= set.latest_version() {
        return;
    }
    let bak = backup_path_for(path, set.scope, current);
    let _ = std::fs::remove_file(&bak);
    match snapshot(conn, &bak) {
        Ok(()) => tracing::info!(
            scope = set.scope,
            "backed up schema {current} to {}",
            bak.display()
        ),
        Err(e) => tracing::warn!(scope = set.scope, "backup before migrating failed: {e}"),
    }
}

impl Store {
    /// Open (creating and migrating) the database file at `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Store> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| StoreError::io(parent, e))?;
        }
        let mut writer = Connection::open(path)?;
        configure(&writer, true)?;
        backup_before_migrating_set(&writer, path, &migrations::STORE_MIGRATIONS);
        migrations::run_set(&mut writer, &migrations::STORE_MIGRATIONS)?;
        let mut readers = Vec::with_capacity(READERS);
        for _ in 0..READERS {
            let r = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            configure(&r, false)?;
            readers.push(Mutex::new(r));
        }
        Self::finish(Some(path.to_path_buf()), writer, readers)
    }

    /// Private in-memory database (reads go through the single connection).
    pub fn open_in_memory() -> Result<Store> {
        let mut writer = Connection::open_in_memory()?;
        configure(&writer, false)?;
        migrations::run_set(&mut writer, &migrations::STORE_MIGRATIONS)?;
        Self::finish(None, writer, Vec::new())
    }

    fn finish(
        path: Option<PathBuf>,
        writer: Connection,
        readers: Vec<Mutex<Connection>>,
    ) -> Result<Store> {
        let store = Store {
            inner: Arc::new(Inner {
                path,
                writer: Mutex::new(writer),
                readers,
                next_reader: AtomicUsize::new(0),
                metadata_version: AtomicU64::new(0),
            }),
        };
        // A crash mid-request must not leave items stuck in flight.
        store.reset_in_flight()?;
        Ok(store)
    }

    /// Counts the writes to the anime and episode-mapping caches since the store was opened
    /// (#251). Data derived from every cached anime (recognition) is rebuilt when this moves,
    /// not on every list edit. Not persisted; clones share it. Read it before the data: it
    /// moves only once a write is over, so a reader that sees the new value sees the new rows.
    pub fn metadata_version(&self) -> u64 {
        self.inner.metadata_version.load(Ordering::Acquire)
    }

    /// [`Store::write`] to the anime or mapping cache, moving [`Store::metadata_version`] once
    /// the transaction is over. Not before it: a reader could take the new version with the
    /// old rows (the write not committed yet) and keep them until the next cache write (#251).
    /// Moved on failure too; one rebuild too many is harmless.
    pub(crate) fn write_metadata<T>(
        &self,
        f: impl FnOnce(&Transaction<'_>) -> Result<T>,
    ) -> Result<T> {
        let out = self.write(f);
        self.bump_metadata_version();
        out
    }

    pub(crate) fn bump_metadata_version(&self) {
        self.inner.metadata_version.fetch_add(1, Ordering::Release);
    }

    /// Run a read-only closure on a read connection.
    pub fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let readers = &self.inner.readers;
        if readers.is_empty() {
            return f(&*lock(&self.inner.writer)?);
        }
        let start = self.inner.next_reader.fetch_add(1, Ordering::Relaxed);
        for i in 0..readers.len() {
            if let Ok(g) = readers[(start + i) % readers.len()].try_lock() {
                return f(&g);
            }
        }
        f(&*lock(&readers[start % readers.len()])?)
    }

    /// Run a closure inside one immediate write transaction; commits on `Ok`, rolls back on `Err`.
    pub fn write<T>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let mut conn = lock(&self.inner.writer)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn schema_version(&self) -> Result<u32> {
        self.schema_version_for(migrations::STORE_SCOPE)
    }

    pub fn schema_version_for(&self, scope: &str) -> Result<u32> {
        self.read(|c| migrations::current_version_for(c, scope))
    }

    /// Run a named migration set through the shared runner (backing up first when a file-backed
    /// database has pending migrations).
    pub fn migrate(&self, set: &migrations::MigrationSet<'_>) -> Result<u32> {
        let mut conn = lock(&self.inner.writer)?;
        if let Some(path) = &self.inner.path {
            backup_before_migrating_set(&conn, path, set);
        }
        migrations::run_set(&mut conn, set)
    }

    // ---- kv meta ------------------------------------------------------------------------

    pub fn kv_get(&self, key: &str) -> Result<Option<String>> {
        self.read(|c| {
            Ok(
                c.query_row("SELECT value FROM kv WHERE key = ?1", [key], |r| r.get(0))
                    .map(Some)
                    .or_else(|e| match e {
                        rusqlite::Error::QueryReturnedNoRows => Ok(None),
                        e => Err(e),
                    })?,
            )
        })
    }

    pub fn kv_set(&self, key: &str, value: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO kv(key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                (key, value),
            )?;
            Ok(())
        })
    }

    pub fn kv_delete(&self, key: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute("DELETE FROM kv WHERE key = ?1", [key])?;
            Ok(())
        })
    }
}

/// `query_row` returning `None` on no rows.
pub(crate) fn opt<T>(r: rusqlite::Result<T>) -> Result<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e.into()),
    }
}
