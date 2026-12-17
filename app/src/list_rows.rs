//! The list rows as `AppState` holds them: read from the store and built whole, or patched
//! for a few anime after an edit (#247). Both give the same rows, order and counts.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::SharedString;
use seiton_core::{Anime, AnimeId, AnimeUserSettings, ListEntry, TitleLanguage};
use seiton_store::Store;

use crate::state::Row;

/// The list as read from the store, before rows are titled and sorted. Read on a worker
/// thread at startup while the platform initializes.
pub struct ListSnapshot {
    user: HashMap<AnimeId, AnimeUserSettings>,
    entries: Vec<ListEntry>,
    anime: HashMap<AnimeId, Anime>,
}

impl ListSnapshot {
    /// Fails when anything cannot be read (#127): an empty list would look like the user's
    /// list was wiped, and empty anime settings would be saved over the stored ones.
    pub fn read(store: &Store) -> seiton_store::Result<Self> {
        let user = store.all_anime_user()?.into_iter().collect();
        Self::with_anime(store, user, store.list_entries()?)
    }

    /// Only what is stored for `ids` (which may repeat), for [`patch`].
    pub fn read_some(store: &Store, ids: &[AnimeId]) -> seiton_store::Result<Self> {
        let mut user = HashMap::new();
        let mut entries = Vec::new();
        let ids: HashSet<AnimeId> = ids.iter().copied().collect();
        for id in ids {
            if let Some(u) = store.get_anime_user(id)? {
                user.insert(id, u);
            }
            entries.extend(store.get_entry(id)?);
        }
        Self::with_anime(store, user, entries)
    }

    fn with_anime(
        store: &Store,
        user: HashMap<AnimeId, AnimeUserSettings>,
        mut entries: Vec<ListEntry>,
    ) -> seiton_store::Result<Self> {
        entries.retain(|e| !e.pending_delete);
        let ids: Vec<AnimeId> = entries.iter().map(|e| e.anime_id).collect();
        let anime = store
            .get_animes(&ids)?
            .into_iter()
            .map(|a| (a.id, a))
            .collect();
        Ok(Self {
            user,
            entries,
            anime,
        })
    }

    fn into_parts(
        self,
        language: TitleLanguage,
    ) -> (HashMap<AnimeId, AnimeUserSettings>, Vec<Arc<Row>>) {
        let Self {
            user,
            entries,
            mut anime,
        } = self;
        let rows = entries
            .into_iter()
            .map(|entry| {
                let anime = anime
                    .remove(&entry.anime_id)
                    .unwrap_or_else(|| Anime::new(entry.anime_id));
                let title = anime.preferred_title(language, user.get(&anime.id));
                let title = if title.is_empty() {
                    format!("Anime #{}", anime.id).into()
                } else {
                    SharedString::from(title.to_owned())
                };
                Arc::new(Row {
                    entry,
                    anime,
                    title,
                })
            })
            .collect();
        (user, rows)
    }

    /// The per-anime settings and the rows, sorted by title.
    pub fn build(
        self,
        language: TitleLanguage,
    ) -> (HashMap<AnimeId, AnimeUserSettings>, Vec<Arc<Row>>) {
        let (user, mut rows) = self.into_parts(language);
        sort(&mut rows);
        (user, rows)
    }
}

/// By title; the same title by id, so a patched list is in the same order as a new one.
fn sort(rows: &mut [Arc<Row>]) {
    rows.sort_by_cached_key(|r| (r.title.to_lowercase(), r.entry.anime_id));
}

/// Where each anime is in `rows`.
pub fn index(rows: &[Arc<Row>]) -> HashMap<AnimeId, usize> {
    rows.iter()
        .enumerate()
        .map(|(i, r)| (r.entry.anime_id, i))
        .collect()
}

/// Entries per group, indexed like `ListGroup::ALL`.
pub fn counts(rows: &[Arc<Row>]) -> [usize; 5] {
    let mut counts = [0; 5];
    for r in rows {
        counts[r.entry.status.group() as usize] += 1;
    }
    counts
}

/// Bring `ids` up to date with `fresh`, which was read for them: rows and settings that are
/// not in it are removed. Sorts and indexes again only when a row came, went or got another
/// title.
pub fn patch(
    user: &mut HashMap<AnimeId, AnimeUserSettings>,
    rows: &mut Vec<Arc<Row>>,
    row_index: &mut HashMap<AnimeId, usize>,
    ids: &[AnimeId],
    fresh: ListSnapshot,
    language: TitleLanguage,
) {
    let (fresh_user, fresh_rows) = fresh.into_parts(language);
    for id in ids {
        user.remove(id);
    }
    user.extend(fresh_user);

    let mut gone: HashSet<AnimeId> = ids
        .iter()
        .copied()
        .filter(|id| row_index.contains_key(id))
        .collect();
    let mut moved = false;
    for row in fresh_rows {
        let id = row.entry.anime_id;
        gone.remove(&id);
        if let Some(&i) = row_index.get(&id) {
            moved |= rows[i].title != row.title;
            rows[i] = row;
        } else {
            row_index.insert(id, rows.len());
            rows.push(row);
            moved = true;
        }
    }
    if !gone.is_empty() {
        rows.retain(|r| !gone.contains(&r.entry.anime_id));
        moved = true;
    }
    if moved {
        sort(rows);
        *row_index = index(rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_core::ListStatus;

    const LANG: TitleLanguage = TitleLanguage::Romaji;

    /// What `AppState` keeps, updated by patches only.
    struct Held {
        store: Store,
        user: HashMap<AnimeId, AnimeUserSettings>,
        rows: Vec<Arc<Row>>,
        index: HashMap<AnimeId, usize>,
    }

    impl Held {
        fn new(titles: &[&str]) -> Self {
            let store = Store::open_in_memory().unwrap();
            let anime: Vec<Anime> = (1..).zip(titles).map(|(id, t)| anime(id, t)).collect();
            store.upsert_animes(&anime, 1).unwrap();
            let entries: Vec<ListEntry> = anime.iter().map(|a| ListEntry::new(a.id)).collect();
            store.replace_list_from_server(&entries).unwrap();
            let (user, rows) = ListSnapshot::read(&store).unwrap().build(LANG);
            let index = index(&rows);
            Self {
                store,
                user,
                rows,
                index,
            }
        }

        fn edit(&self, id: u32, f: impl FnOnce(&mut ListEntry)) {
            let id = AnimeId(id);
            let stored = self.store.get_entry(id).unwrap();
            let mut e = stored.unwrap_or_else(|| ListEntry::new(id));
            f(&mut e);
            self.store.apply_edit(id, &e, 5).unwrap();
        }

        /// Patch `ids`, check against a full read, and return the ids in row order.
        fn patch(&mut self, ids: &[u32]) -> Vec<u32> {
            let ids: Vec<AnimeId> = ids.iter().copied().map(AnimeId).collect();
            let fresh = ListSnapshot::read_some(&self.store, &ids).unwrap();
            patch(
                &mut self.user,
                &mut self.rows,
                &mut self.index,
                &ids,
                fresh,
                LANG,
            );
            let (user, rows) = ListSnapshot::read(&self.store).unwrap().build(LANG);
            let key = |rows: &[Arc<Row>]| -> Vec<_> {
                let row = |r: &Arc<Row>| (r.entry.clone(), r.anime.clone(), r.title.clone());
                rows.iter().map(row).collect()
            };
            assert_eq!(key(&self.rows), key(&rows));
            assert_eq!(self.user, user);
            assert_eq!(self.index, index(&rows));
            assert_eq!(counts(&self.rows), counts(&rows));
            self.rows.iter().map(|r| r.entry.anime_id.0).collect()
        }
    }

    fn anime(id: u32, title: &str) -> Anime {
        let mut a = Anime::new(AnimeId(id));
        a.titles.romaji = title.into();
        a
    }

    #[test]
    fn progress_edit_replaces_one_row_in_place() {
        let mut h = Held::new(&["b", "A", "c"]);
        let before = h.rows.clone();
        h.edit(1, |e| e.progress = 3);
        assert_eq!(h.patch(&[1]), [2, 1, 3]);
        assert_eq!(h.rows[1].entry.progress, 3);
        // The others are the same rows, not read again.
        assert!(Arc::ptr_eq(&before[0], &h.rows[0]));
        assert!(Arc::ptr_eq(&before[2], &h.rows[2]));
    }

    #[test]
    fn status_edit_moves_the_counts() {
        let mut h = Held::new(&["a", "b"]);
        assert_eq!(counts(&h.rows).iter().sum::<usize>(), 2);
        let before = counts(&h.rows);
        h.edit(2, |e| e.status = ListStatus::Completed);
        h.patch(&[2]);
        assert_ne!(counts(&h.rows), before);
        assert_eq!(counts(&h.rows).iter().sum::<usize>(), 2);
    }

    #[test]
    fn add_and_remove_keep_the_order() {
        let mut h = Held::new(&["b", "d"]);
        h.store.upsert_anime(&anime(9, "C"), 2).unwrap();
        h.edit(9, |_| {});
        assert_eq!(h.patch(&[9]), [1, 9, 2]);
        // Removed: first only marked, as its delete is queued.
        h.edit(1, |e| e.pending_delete = true);
        assert_eq!(h.patch(&[1]), [9, 2]);
        // An anime that is not listed, or not known at all, changes nothing.
        assert_eq!(h.patch(&[1, 77]), [9, 2]);
        // Undo brings it back.
        h.edit(1, |e| e.pending_delete = false);
        assert_eq!(h.patch(&[1]), [1, 9, 2]);
        // Listed without cached metadata: titled by its id.
        h.edit(50, |_| {});
        assert_eq!(h.patch(&[50]), [50, 1, 9, 2]);
    }

    #[test]
    fn title_change_sorts_again() {
        let mut h = Held::new(&["a", "b", "c"]);
        let named = |display_title: &str| AnimeUserSettings {
            display_title: display_title.into(),
            ..Default::default()
        };
        h.store.set_anime_user(AnimeId(1), &named("Z")).unwrap();
        assert_eq!(h.patch(&[1]), [2, 3, 1]);
        // The same title as another: by id, as in a full read.
        h.store.set_anime_user(AnimeId(3), &named("B")).unwrap();
        assert_eq!(h.patch(&[3]), [2, 3, 1]);
        h.store.set_anime_user(AnimeId(1), &named("b")).unwrap();
        assert_eq!(h.patch(&[1]), [1, 2, 3]);
        // Cleared settings leave the map again.
        h.store.set_anime_user(AnimeId(1), &named("")).unwrap();
        assert_eq!(h.patch(&[1]), [1, 2, 3]);
        assert!(!h.user.contains_key(&AnimeId(1)));
    }

    #[test]
    fn batch_with_repeated_ids() {
        let mut h = Held::new(&["a", "b", "c", "d"]);
        h.store.upsert_anime(&anime(8, "bb"), 2).unwrap();
        h.edit(8, |_| {});
        h.edit(1, |e| e.pending_delete = true);
        h.edit(3, |e| e.score = 70);
        assert_eq!(h.patch(&[8, 1, 3, 8, 1, 3]), [2, 8, 3, 4]);
    }
}
