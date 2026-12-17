//! Store error type.

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("Could not read or save local data")]
    Sqlite(#[from] rusqlite::Error),
    #[error("Could not read saved data")]
    Json(#[from] serde_json::Error),
    #[error("Could not access {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Could not update local database")]
    Migration(String),
    #[error(
        "This data was created by a newer version of Seiton (schema {found}; supported up to {supported})."
    )]
    NewerSchema { found: u32, supported: u32 },
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("Invalid data: {0}")]
    Invalid(String),
    #[error("Local database is unavailable")]
    Poisoned,
}

pub type Result<T> = std::result::Result<T, StoreError>;

impl StoreError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        StoreError::Io {
            path: path.into(),
            source,
        }
    }
}
