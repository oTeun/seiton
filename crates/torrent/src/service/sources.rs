//! Per-anime prefs, feed sources and the cache (11.1, 11.6).

use super::check::feed_error_text;
use super::{FeedTest, TorrentService};
use crate::feed::parse_rss;
use crate::model::{FeedSource, MediaId};
use crate::net::{FeedFetch, fetch_feed};
use crate::repo::AnimePrefs;
use std::path::PathBuf;

impl TorrentService {
    // ---- per-anime prefs, sources, cache ------------------------------------------------------

    pub fn anime_prefs(&self, id: MediaId) -> AnimePrefs {
        self.inner.db.anime_prefs(id).unwrap_or_default()
    }

    pub fn set_anime_prefs(&self, id: MediaId, p: AnimePrefs) {
        self.report(self.inner.db.set_anime_prefs(id, &p));
    }

    pub fn sources(&self) -> Vec<FeedSource> {
        self.inner.db.sources().unwrap_or_default()
    }

    pub fn save_source(&self, s: FeedSource) {
        self.report(self.inner.db.save_source(&s));
    }

    pub fn delete_source(&self, id: &str) {
        self.report(self.inner.db.delete_source(id));
    }

    pub(super) fn torrent_dir(&self, source_id: &str) -> PathBuf {
        let st = self.state();
        let custom = st.settings.download.torrent_file_dir.trim().to_string();
        if custom.is_empty() {
            st.config
                .data_dir
                .join("torrents")
                .join(crate::util::sanitize_file_name(source_id))
        } else {
            PathBuf::from(custom)
        }
    }

    /// Bytes of the cached feeds and searches (11.6).
    pub fn cache_bytes(&self) -> u64 {
        self.inner.db.snapshot_bytes().unwrap_or_default()
    }

    /// Forget the cached feeds and searches. The archive, the queue and the `.torrent` files a
    /// retry reads stay.
    pub fn clear_cache(&self) {
        self.report(self.inner.db.clear_snapshots());
        self.state().search_cache.clear();
    }

    /// Test a feed URL (Discovery "Test" button).
    pub async fn test_feed(&self, url: &str) -> Result<FeedTest, String> {
        let body = match fetch_feed(self.inner.http.as_ref(), url, None, None)
            .await
            .map_err(|e| e.message)?
        {
            FeedFetch::Body { body, .. } => body,
            FeedFetch::NotModified => String::new(),
        };
        let feed = parse_rss(&body).map_err(|e| feed_error_text(&e, url))?;
        let kind = crate::feed::detect_source(if feed.link.is_empty() {
            url
        } else {
            &feed.link
        });
        Ok(FeedTest {
            item_count: feed.items.len(),
            first_title: feed.items.first().map(|i| i.title.clone()),
            kind,
        })
    }
}
