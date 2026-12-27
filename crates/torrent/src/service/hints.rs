//! Released-episode hints (7.6) and library availability.

use super::TorrentService;
use crate::model::{AnimeLookup, LibraryInfo, MediaId};
use std::collections::HashMap;

/// `kv` key of the released-episode hints (7.6): JSON `{media id: episode}`.
const RELEASED_KEY: &str = "torrent.released_episodes";

impl TorrentService {
    /// The library after an index: episode availability, anime folders and library folders.
    pub fn set_library(&self, library: LibraryInfo) {
        let mut st = self.state();
        if st.library == library {
            return;
        }
        st.library = library;
        st.pending.reexamine = true;
        st.followed_at = Some(0);
        drop(st);
        self.wake();
    }

    /// 7.6: raise the persisted "released up to episode N" hint of identified items.
    pub(super) fn note_released_episodes(
        &self,
        items: &[crate::model::ExaminedItem],
        lookup: &dyn AnimeLookup,
    ) {
        let mut hints = self.released_episodes();
        let mut changed = false;
        for it in items {
            let Some(id) = it.media_id else { continue };
            let high = it.episode_range().1;
            let count = lookup
                .anime(id)
                .and_then(|a| a.episode_count)
                .filter(|c| *c > 0);
            if high == 0 || count.is_some_and(|c| high > c) {
                continue;
            }
            let e = hints.entry(id.0).or_insert(0);
            if high > *e {
                *e = high;
                changed = true;
            }
        }
        if changed && let Ok(json) = serde_json::to_string(&hints) {
            let _ = self.inner.db.store().kv_set(RELEASED_KEY, &json);
        }
    }

    pub(super) fn released_episodes(&self) -> std::collections::BTreeMap<u32, u32> {
        self.inner
            .db
            .store()
            .kv_get(RELEASED_KEY)
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Highest episode of `id` seen released in a torrent feed (7.6, P2 hint).
    pub fn released_episode(&self, id: MediaId) -> Option<u32> {
        self.released_episodes().get(&id.0).copied()
    }

    /// Every released-episode hint (7.6); the app caches it for the airing estimates.
    pub fn released_episode_hints(&self) -> HashMap<MediaId, u32> {
        self.released_episodes()
            .into_iter()
            .map(|(id, ep)| (MediaId(id), ep))
            .collect()
    }
}
