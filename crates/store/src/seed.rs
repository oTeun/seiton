//! Private data folders for PR test builds, seeded once from the main one, so a test build
//! never migrates (or otherwise touches) the data the installed Seiton uses.

use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use crate::db::snapshot;
use crate::error::{Result, StoreError};
use crate::migrations;
use crate::paths::DataDirs;

/// Folder under the main data dir holding one private data dir per test build.
const TEST_BUILDS: &str = "test-builds";

/// Top-level entries not copied into a test build: logs, the poster cache (re-downloaded),
/// other test builds, the database files (snapshotted instead) and migration backups.
fn skipped(name: &str) -> bool {
    matches!(name, "logs" | "images" | TEST_BUILDS)
        || name.starts_with("seiton.sqlite")
        || name.ends_with(".partial")
}

/// `pr-30` for a PR test build (version `0.1.30-pr.30`); `None` for releases and local builds.
pub fn test_build_tag(version: &str) -> Option<String> {
    let n = version.split_once("-pr.")?.1;
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then(|| format!("pr-{n}"))
}

impl DataDirs {
    /// The private data dir of test build `tag` (e.g. `pr-30`) inside this one.
    pub fn test_build(&self, tag: &str) -> DataDirs {
        DataDirs::at(self.root().join(TEST_BUILDS).join(tag))
    }

    /// Create this dir as a copy of `source` unless it already exists: settings, session,
    /// other folders and a snapshot of the database without the poster cache (its rows point at
    /// `source`'s files). A database newer than this build, or one that cannot be read, is
    /// left out; the list then comes back from AniList. Returns whether it seeded.
    pub fn seed_from(&self, source: &DataDirs) -> Result<bool> {
        let root = self.root();
        if root.exists() {
            return Ok(false);
        }
        let mut partial = root.as_os_str().to_os_string();
        partial.push(".partial");
        let tmp = Path::new(&partial);
        let _ = std::fs::remove_dir_all(tmp);
        std::fs::create_dir_all(tmp).map_err(|e| StoreError::io(tmp, e))?;
        if let Ok(entries) = std::fs::read_dir(source.root()) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if !skipped(&name.to_string_lossy()) {
                    copy_tree(&entry.path(), &tmp.join(&name))?;
                }
            }
        }
        if source.db_path().is_file()
            && let Err(e) = snapshot_db(&source.db_path(), &tmp.join("seiton.sqlite"))
        {
            tracing::warn!("test build starts without the main database: {e}");
            let _ = std::fs::remove_file(tmp.join("seiton.sqlite"));
        }
        std::fs::rename(tmp, root).map_err(|e| StoreError::io(root, e))?;
        Ok(true)
    }
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to).map_err(|e| StoreError::io(to, e))?;
        for entry in std::fs::read_dir(from).map_err(|e| StoreError::io(from, e))? {
            let entry = entry.map_err(|e| StoreError::io(from, e))?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else {
        std::fs::copy(from, to).map_err(|e| StoreError::io(from, e))?;
    }
    Ok(())
}

/// Copy the database at `from` to `to`, refusing one this build cannot open, and drop the
/// poster cache rows from the copy.
fn snapshot_db(from: &Path, to: &Path) -> Result<()> {
    let src = Connection::open_with_flags(from, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    src.busy_timeout(std::time::Duration::from_secs(5))?;
    let found: u32 = src
        .query_row("SELECT MAX(version) FROM schema_version", [], |r| {
            r.get::<_, Option<u32>>(0)
        })?
        .unwrap_or(0);
    let supported = migrations::latest_version();
    if found > supported {
        return Err(StoreError::NewerSchema { found, supported });
    }
    snapshot(&src, to)?;
    drop(src);
    Connection::open(to)?.execute("DELETE FROM image_meta", [])?;
    Ok(())
}
