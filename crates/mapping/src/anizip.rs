//! AniZip provider.

use crate::{AnimeMapping, BoxFuture, FetchedMapping, MappingError, MappingProvider};

pub const DEFAULT_BASE_URL: &str = "https://api.ani.zip";

/// Fetches `{base}/v1/episodes?anilist_id=<id>` (the endpoint Seanime uses).
#[derive(Clone, Debug)]
pub struct AniZipProvider {
    client: reqwest::Client,
    base_url: String,
}

impl AniZipProvider {
    /// Use a shared, already-configured client (proxy, User-Agent, timeouts; see
    /// `seiton_anilist::HttpConfig::build_client`).
    pub fn new(client: reqwest::Client, base_url: impl Into<String>) -> Self {
        Self {
            client,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
        }
    }

    /// Default base URL with a plain client.
    pub fn with_client(client: reqwest::Client) -> Self {
        Self::new(client, DEFAULT_BASE_URL)
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn url_for(&self, anilist_id: u32) -> String {
        format!("{}/v1/episodes?anilist_id={anilist_id}", self.base_url)
    }

    async fn fetch_inner(&self, anilist_id: u32) -> Result<FetchedMapping, MappingError> {
        let resp = self
            .client
            .get(self.url_for(anilist_id))
            .send()
            .await
            .map_err(|e| MappingError::Offline(e.to_string()))?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(MappingError::NotFound(anilist_id));
        }
        if !status.is_success() {
            return Err(MappingError::Http(status.as_u16()));
        }
        let raw_json = resp
            .text()
            .await
            .map_err(|e| MappingError::Offline(e.to_string()))?;
        let mapping =
            AnimeMapping::from_json(&raw_json).map_err(|e| MappingError::Parse(e.to_string()))?;
        if mapping.is_empty() {
            return Err(MappingError::NotFound(anilist_id));
        }
        Ok(FetchedMapping { mapping, raw_json })
    }
}

impl MappingProvider for AniZipProvider {
    fn fetch(&self, anilist_id: u32) -> BoxFuture<'_, Result<FetchedMapping, MappingError>> {
        Box::pin(self.fetch_inner(anilist_id))
    }
}
