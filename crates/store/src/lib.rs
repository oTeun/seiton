//! seiton-store (DATA-01): SQLite source of truth (offline-first), the persistent queue, caches,
//! and the settings/session JSON files. No network, no UI; all calls are synchronous.
//!
//! Time is always passed in as unix seconds (`now`) so behaviour is deterministic.

mod anime;
pub mod cache;
mod caches;
mod db;
mod error;
mod history;
mod list;
pub mod migrations;
mod paths;
mod position;
pub mod queue;
mod seed;
pub mod settings;

pub use cache::{CacheKind, CacheTtls, is_stale};
pub use caches::{
    AiringRow, CachedMapping, CachedSearch, FileAction, ImageMeta, LocalDirRow, LocalFileRow,
    PastAiring,
};
pub use db::{Store, backup_path, backup_path_for};
pub use error::{Result, StoreError};
pub use history::{HistoryKind, HistoryRow};
pub use list::{EditOutcome, ServerMergeStats};
pub use paths::DataDirs;
pub use position::EpisodePosition;
pub use queue::{CompleteOutcome, QueueAction, QueueItem, RETRY_SECS, SETTLE_SECS};
pub use seed::test_build_tag;
pub use settings::{Session, Settings};

#[cfg(test)]
mod tests;
