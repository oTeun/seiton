//! Per-anime prefs, feed sources and the cache (11.1, 11.6).

use super::check::feed_error_text;
use super::{CacheStats, FeedTest, TorrentService};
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

    pub(super) fn torrent_root(&self) -> PathBuf {
        let st = self.state();
        let custom = st.settings.download.torrent_file_dir.trim().to_string();
        if custom.is_empty() {
            st.config.data_dir.join("torrents")
        } else {
            PathBuf::from(custom)
        }
    }

    pub fn cache_stats(&self) -> CacheStats {
        let mut files = (0usize, 0u64);
        let mut stack = vec![self.torrent_root()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "torrent") {
                    files.0 += 1;
                    files.1 += e.metadata().map_or(0, |m| m.len());
                }
            }
        }
        CacheStats {
            torrent_files: files,
            history: self.archive().len(),
            feed_cache: self.inner.db.snapshot_stats(false).unwrap_or_default(),
            search_cache: self.inner.db.snapshot_stats(true).unwrap_or_default(),
        }
    }

    pub fn clear_torrent_files(&self) {
        let mut stack = vec![self.torrent_root()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "torrent") {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
    }

    pub fn clear_feed_cache(&self, search: bool) {
        self.report(self.inner.db.clear_snapshots(search));
        if search {
            self.state().search_cache.clear();
        }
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
