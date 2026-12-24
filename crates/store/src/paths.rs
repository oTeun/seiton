//! Per-OS data directory layout with a portable-mode override.

use crate::error::{Result, StoreError};
use std::path::{Path, PathBuf};

/// Where Seiton keeps its files. Everything lives under `root`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataDirs {
    root: PathBuf,
}

impl DataDirs {
    /// Use `root_override` (portable mode / `--data-dir`) or the per-OS data dir.
    pub fn resolve(root_override: Option<&Path>) -> Result<DataDirs> {
        if let Some(p) = root_override {
            return Ok(DataDirs::at(p));
        }
        let dirs = directories::ProjectDirs::from("", "", "Seiton")
            .ok_or_else(|| StoreError::Invalid("no home directory for data dir".into()))?;
        Ok(DataDirs::at(dirs.data_dir()))
    }

    pub fn at(root: impl Into<PathBuf>) -> DataDirs {
        DataDirs { root: root.into() }
    }

    /// DATA-06: if a `portable` marker file sits next to the executable, data lives in
    /// `<exe dir>/data`.
    pub fn portable_override(exe_dir: &Path) -> Option<PathBuf> {
        exe_dir
            .join("portable")
            .exists()
            .then(|| exe_dir.join("data"))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn settings_path(&self) -> PathBuf {
        self.root.join("settings.json")
    }
    pub fn session_path(&self) -> PathBuf {
        self.root.join("session.json")
    }
    pub fn db_path(&self) -> PathBuf {
        self.root.join("seiton.sqlite")
    }
    pub fn images_dir(&self) -> PathBuf {
        self.root.join("images")
    }
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// The user's Downloads folder, where the built-in torrent client saves without a folder.
    pub fn downloads_folder() -> Option<PathBuf> {
        let dirs = directories::UserDirs::new()?;
        // Linux without xdg-user-dirs has no configured one.
        Some(
            dirs.download_dir()
                .map_or_else(|| dirs.home_dir().join("Downloads"), Path::to_path_buf),
        )
    }

    /// Create the root directory.
    pub fn ensure(&self) -> Result<()> {
        std::fs::create_dir_all(&self.root).map_err(|e| StoreError::io(&self.root, e))
    }
}
