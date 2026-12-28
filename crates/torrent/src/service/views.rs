//! The anime as releases are compared with them (7.3), read from the store.

use super::TorrentService;
use crate::examine::ReleaseIdentifier;
use crate::lookup::StoreSnapshot;
use crate::model::{AnimeView, MediaId, SnapshotLookup};
use seiton_core::FuzzyDate;
use std::sync::Arc;

impl TorrentService {
    pub(super) fn store_snapshot(&self) -> StoreSnapshot {
        StoreSnapshot::read(
            self.inner.db.store(),
            self.inner.db.all_anime_prefs().unwrap_or_default(),
        )
    }

    /// Current anime views (built from the store). Reads the whole anime cache and list, so
    /// never call it on the UI thread (#254); [`Self::anime_views`] is for a few anime.
    pub fn anime_lookup(&self) -> SnapshotLookup {
        self.lookup_from(&self.store_snapshot())
    }

    /// The views of `ids` only, read by id.
    pub fn anime_views(&self, ids: &[MediaId]) -> SnapshotLookup {
        let db = &self.inner.db;
        let prefs = ids
            .iter()
            .filter_map(|id| Some((*id, db.anime_prefs(*id).ok()?)))
            .collect();
        self.lookup_from(&StoreSnapshot::read_ids(db.store(), ids, prefs))
    }

    /// The view of one anime, `None` when it is not cached.
    pub fn anime_view(&self, id: MediaId) -> Option<AnimeView> {
        let db = &self.inner.db;
        let anime = db.store().get_anime(id).ok()??;
        let entry = db.store().get_entry(id).ok().flatten();
        let user = db.store().get_anime_user(id).ok().flatten();
        let prefs = db.anime_prefs(id).ok();
        let (lang, folder) = {
            let st = self.state();
            (
                st.config.title_language,
                st.library.folders.get(&id).cloned(),
            )
        };
        let mut view =
            crate::lookup::anime_view(&anime, entry.as_ref(), user.as_ref(), prefs.as_ref(), lang);
        if view.folder.is_none() {
            view.folder = folder;
        }
        Some(view)
    }

    fn lookup_from(&self, snap: &StoreSnapshot) -> SnapshotLookup {
        let (lang, library) = {
            let st = self.state();
            (st.config.title_language, st.library.clone())
        };
        snap.lookup(lang, &library)
    }

    pub(super) fn today(&self) -> FuzzyDate {
        let off = self.state().config.utc_offset_secs;
        seiton_core::date::local_today(self.now(), off)
    }

    pub(super) fn identifier(&self, snap: &StoreSnapshot) -> Arc<dyn ReleaseIdentifier> {
        if let Some(i) = self.state().identifier.clone() {
            return i;
        }
        let include = self.state().settings.identify.include_cached_airing;
        let id: Arc<dyn ReleaseIdentifier> =
            Arc::new(snap.identifier(self.inner.db.store(), include, self.today()));
        self.state().identifier = Some(id.clone());
        id
    }
}
