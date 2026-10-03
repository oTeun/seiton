//! seiton-store: SQLite source of truth (offline-first), the persistent sync queue, caches,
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
pub mod queue;
pub mod settings;

pub use cache::{CacheKind, CacheSize, CacheTtls, is_stale};
pub use caches::{
    AiringRow, CachedMapping, CachedSearch, FileAction, ImageMeta, LocalDirRow, LocalFileRow,
};
pub use db::Store;
pub use error::{Result, StoreError};
pub use history::{HistoryKind, HistoryRow};
pub use list::{EditOutcome, ServerMergeStats};
pub use paths::DataDirs;
pub use queue::{CompleteOutcome, QueueAction, QueueItem, RETRY_SECS, SETTLE_SECS};
pub use settings::{Session, Settings};

#[cfg(test)]
mod tests;
