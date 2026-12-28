//! Per-anime prefs, sources and the cache (11.1, 11.6).

use super::TorrentService;
use crate::model::{FeedSource, MediaId};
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

    /// Where releases are searched for (defaults to AnimeTosho, Decisions 21). `None` if the
    /// chosen source was deleted: never silently replaced with another site.
    pub(super) fn search_source(&self) -> Option<FeedSource> {
        let id = self.state().settings.discovery.search_source_id.clone();
        self.sources().into_iter().find(|s| s.id == id)
    }

    pub(super) fn trackers(&self) -> Vec<String> {
        self.state().settings.download.trackers.clone()
    }

    pub fn save_source(&self, s: FeedSource) {
        self.report(self.inner.db.save_source(&s));
    }

    pub fn delete_source(&self, id: &str) {
        self.report(self.inner.db.delete_source(id));
    }

    pub(super) fn torrent_dir(&self, source_id: &str) -> PathBuf {
        self.state()
            .config
            .data_dir
            .join("torrents")
            .join(crate::util::sanitize_file_name(source_id))
    }

    /// Bytes of the cached searches and `.torrent` file lists (11.6).
    pub fn cache_bytes(&self) -> u64 {
        self.inner.db.snapshot_bytes().unwrap_or_default()
            + self
                .inner
                .db
                .torrent_files_cache_bytes()
                .unwrap_or_default()
    }

    /// Forget the cached searches and `.torrent` file lists. The queue and the `.torrent` files a
    /// retry reads stay.
    pub fn clear_cache(&self) {
        self.report(self.inner.db.clear_snapshots());
        self.report(self.inner.db.clear_torrent_files_cache());
        self.state().search_cache.clear();
    }
}
