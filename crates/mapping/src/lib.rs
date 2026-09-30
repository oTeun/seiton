//! seiton-mapping: episode/ID mapping providers (MATCH-23).
//!
//! A [`MappingProvider`] resolves an AniList id to an [`AnimeMapping`]: cross-service ids
//! (AniDB, MAL, TVDB...) and per-episode metadata, including absolute episode numbers that the
//! hydrator uses to convert absolute numbering to per-season numbering (MATCH-14).
//!
//! The default provider is [`AniZipProvider`]. Seanime calls `GET {base}/v1/episodes?anilist_id=<id>`
//! on `https://api.ani.zip` (its `anizip.FetchAniZipMedia`), so we do the same; the response
//! contains `mappings`, `episodes`, `episodeCount` and `specialCount` in one document.

mod anizip;
mod model;

pub use anizip::{AniZipProvider, DEFAULT_BASE_URL};
pub use model::{AnimeMapping, EpisodeMeta, Mappings};

use std::future::Future;
use std::pin::Pin;

/// Boxed future used by the object-safe [`MappingProvider`] trait.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, thiserror::Error)]
pub enum MappingError {
    /// The provider has no data for this id (HTTP 404 / empty document).
    #[error("no mapping data for AniList id {0}")]
    NotFound(u32),
    /// Connect/DNS/timeout failure: treat as offline, keep the cached mapping.
    #[error("mapping provider unreachable: {0}")]
    Offline(String),
    /// Non-success HTTP status other than 404.
    #[error("mapping provider returned HTTP {0}")]
    Http(u16),
    #[error("could not parse mapping response: {0}")]
    Parse(String),
}

/// A fetched mapping together with the verbatim response body (for the `mapping` cache table).
#[derive(Clone, Debug, PartialEq)]
pub struct FetchedMapping {
    pub mapping: AnimeMapping,
    pub raw_json: String,
}

pub trait MappingProvider: Send + Sync {
    /// Fetch the mapping for an AniList media id.
    fn fetch(&self, anilist_id: u32) -> BoxFuture<'_, Result<FetchedMapping, MappingError>>;
}
