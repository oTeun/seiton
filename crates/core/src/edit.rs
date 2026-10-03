//! Pure list-entry edit semantics (Taiga `entryWithEpisodeWatched`, media dialog rules) and the
//! dirty-field/patch types the sync queue is built on.

use crate::anime::Anime;
use crate::date::FuzzyDate;
use crate::entry::{ListEntry, is_in_list};
use crate::enums::ListStatus;
use crate::ids::AnimeId;
use bitflags::bitflags;
use serde::{Deserialize, Serialize};

bitflags! {
    /// Which entry fields changed locally and still need pushing (Taiga `Field`, plus `PRIVATE`).
    /// Rewatching is not a separate flag: it is the `Repeating` status.
    /// Serializes via bitflags' own serde support (human-readable: "PROGRESS | NOTES").
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
    pub struct DirtyFields: u16 {
        const PROGRESS  = 1 << 0;
        const SCORE     = 1 << 1;
        const STATUS    = 1 << 2;
        const REPEAT    = 1 << 3;
        const STARTED   = 1 << 4;
        const COMPLETED = 1 << 5;
        const NOTES     = 1 << 6;
        const PRIVATE   = 1 << 7;
    }
}

/// Changed field values for one entry, merged across edits. `None` = untouched.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ListStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<FuzzyDate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<FuzzyDate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private: Option<bool>,
}

impl EntryPatch {
    /// Fields that differ between `old` and `new` (Taiga `list::save` diff). With no `old`
    /// (entry being added) the status is always included so the add carries it.
    pub fn from_diff(old: Option<&ListEntry>, new: &ListEntry) -> Self {
        let base = old.cloned().unwrap_or_else(|| ListEntry::new(new.anime_id));
        let mut p = EntryPatch::default();
        if base.progress != new.progress {
            p.progress = Some(new.progress);
        }
        if base.score != new.score {
            p.score = Some(new.score);
        }
        if base.status != new.status || old.is_none() {
            p.status = Some(new.status);
        }
        if base.repeat != new.repeat {
            p.repeat = Some(new.repeat);
        }
        if base.started_at != new.started_at {
            p.started_at = Some(new.started_at);
        }
        if base.completed_at != new.completed_at {
            p.completed_at = Some(new.completed_at);
        }
        if base.notes != new.notes {
            p.notes = Some(new.notes.clone());
        }
        if base.private != new.private {
            p.private = Some(new.private);
        }
        p
    }

    /// Patch carrying the current values of the `dirty` fields of `entry`.
    pub fn from_entry(entry: &ListEntry, dirty: DirtyFields) -> Self {
        let mut p = EntryPatch::default();
        if dirty.contains(DirtyFields::PROGRESS) {
            p.progress = Some(entry.progress);
        }
        if dirty.contains(DirtyFields::SCORE) {
            p.score = Some(entry.score);
        }
        if dirty.contains(DirtyFields::STATUS) {
            p.status = Some(entry.status);
        }
        if dirty.contains(DirtyFields::REPEAT) {
            p.repeat = Some(entry.repeat);
        }
        if dirty.contains(DirtyFields::STARTED) {
            p.started_at = Some(entry.started_at);
        }
        if dirty.contains(DirtyFields::COMPLETED) {
            p.completed_at = Some(entry.completed_at);
        }
        if dirty.contains(DirtyFields::NOTES) {
            p.notes = Some(entry.notes.clone());
        }
        if dirty.contains(DirtyFields::PRIVATE) {
            p.private = Some(entry.private);
        }
        p
    }

    /// Dirty mask of this patch.
    pub fn dirty(&self) -> DirtyFields {
        let mut d = DirtyFields::empty();
        d.set(DirtyFields::PROGRESS, self.progress.is_some());
        d.set(DirtyFields::SCORE, self.score.is_some());
        d.set(DirtyFields::STATUS, self.status.is_some());
        d.set(DirtyFields::REPEAT, self.repeat.is_some());
        d.set(DirtyFields::STARTED, self.started_at.is_some());
        d.set(DirtyFields::COMPLETED, self.completed_at.is_some());
        d.set(DirtyFields::NOTES, self.notes.is_some());
        d.set(DirtyFields::PRIVATE, self.private.is_some());
        d
    }

    pub fn is_empty(&self) -> bool {
        self.dirty().is_empty()
    }

    /// Merge a later patch on top of this one (later values win, union of fields).
    pub fn merge(&mut self, later: &EntryPatch) {
        fn take<T: Clone>(dst: &mut Option<T>, src: &Option<T>) {
            if src.is_some() {
                dst.clone_from(src);
            }
        }
        take(&mut self.progress, &later.progress);
        take(&mut self.score, &later.score);
        take(&mut self.status, &later.status);
        take(&mut self.repeat, &later.repeat);
        take(&mut self.started_at, &later.started_at);
        take(&mut self.completed_at, &later.completed_at);
        take(&mut self.notes, &later.notes);
        take(&mut self.private, &later.private);
    }

    /// Copy of this patch restricted to `keep`.
    pub fn restricted(&self, keep: DirtyFields) -> EntryPatch {
        let mut p = self.clone();
        if !keep.contains(DirtyFields::PROGRESS) {
            p.progress = None;
        }
        if !keep.contains(DirtyFields::SCORE) {
            p.score = None;
        }
        if !keep.contains(DirtyFields::STATUS) {
            p.status = None;
        }
        if !keep.contains(DirtyFields::REPEAT) {
            p.repeat = None;
        }
        if !keep.contains(DirtyFields::STARTED) {
            p.started_at = None;
        }
        if !keep.contains(DirtyFields::COMPLETED) {
            p.completed_at = None;
        }
        if !keep.contains(DirtyFields::NOTES) {
            p.notes = None;
        }
        if !keep.contains(DirtyFields::PRIVATE) {
            p.private = None;
        }
        p
    }

    /// Apply the patched fields onto `entry`.
    pub fn apply_to(&self, entry: &mut ListEntry) {
        if let Some(v) = self.progress {
            entry.progress = v;
        }
        if let Some(v) = self.score {
            entry.score = v;
        }
        if let Some(v) = self.status {
            entry.status = v;
        }
        if let Some(v) = self.repeat {
            entry.repeat = v;
        }
        if let Some(v) = self.started_at {
            entry.started_at = v;
        }
        if let Some(v) = self.completed_at {
            entry.completed_at = v;
        }
        if let Some(v) = &self.notes {
            entry.notes.clone_from(v);
        }
        if let Some(v) = self.private {
            entry.private = v;
        }
    }
}

/// Reconcile a server response with local state (Taiga queue `reconcile`): start from the server
/// entry but keep the local values of `keep` (fields edited while the request was in flight).
pub fn merge_server_entry(local: &ListEntry, server: &ListEntry, keep: DirtyFields) -> ListEntry {
    let mut out = server.clone();
    EntryPatch::from_entry(local, keep).apply_to(&mut out);
    out.anime_id = local.anime_id;
    out.updated_at = local.updated_at.max(server.updated_at);
    out
}

/// Taiga `entryWithEpisodeWatched`: the entry after episode `number` was watched.
///
/// * progress = `number`
/// * `number == 1` and no start date: start date = `today`
/// * `number == total` (total known): completion date = `today` if unset
/// * rewatching (Repeating) at the final episode: repeat + 1, back to Completed
/// * final episode: Completed; otherwise Current unless rewatching (so Planning/Paused/Dropped
///   entries move to Watching when progress starts).
///
/// An absent entry or one pending deletion starts from a fresh entry. `updated_at` is left for
/// the store to stamp (Taiga sets it in `save`).
pub fn entry_with_episode_watched(
    anime: &Anime,
    entry: Option<&ListEntry>,
    number: u32,
    today: FuzzyDate,
) -> ListEntry {
    let mut e = match entry {
        Some(e) if is_in_list(Some(e)) => e.clone(),
        _ => ListEntry::new(anime.id),
    };
    let is_final = anime.total_episodes().is_some_and(|t| number == t);

    e.progress = number;
    if number == 1 && e.started_at.is_empty() {
        e.started_at = today;
    }
    if is_final && e.completed_at.is_empty() {
        e.completed_at = today;
    }
    if e.status.is_rewatching() && is_final {
        e.repeat += 1;
    }
    if is_final {
        e.status = ListStatus::Completed;
    } else if !e.status.is_rewatching() {
        e.status = ListStatus::Current;
    }
    e
}

/// Details-dialog rule: switching status to Completed (from something else) fills progress with
/// the total when it is known. Returns the updated draft.
pub fn change_status(
    draft: &ListEntry,
    original_status: Option<ListStatus>,
    new: ListStatus,
    anime: &Anime,
) -> ListEntry {
    let mut e = draft.clone();
    e.status = new;
    if new == ListStatus::Completed
        && original_status != Some(ListStatus::Completed)
        && let Some(total) = anime.total_episodes()
    {
        e.progress = total;
    }
    e
}

/// Details-dialog "Rewatching" checkbox on a draft edit of `original`.
///
/// Enabling sets status to Repeating and, if the entry was Completed and progress was untouched,
/// resets progress to 0. Disabling restores the original status (Current if it was Repeating) and
/// restores the original progress if the draft had been reset to 0.
pub fn toggle_rewatching(draft: &ListEntry, original: &ListEntry, enabled: bool) -> ListEntry {
    let mut e = draft.clone();
    if enabled {
        e.status = ListStatus::Repeating;
        if original.status == ListStatus::Completed && draft.progress == original.progress {
            e.progress = 0;
        }
    } else {
        e.status = if original.status == ListStatus::Repeating {
            ListStatus::Current
        } else {
            original.status
        };
        if draft.progress == 0 {
            e.progress = original.progress;
        }
    }
    e
}

/// Entry for a newly added anime with the given status (progress 0; Completed with a known total
/// fills progress).
pub fn new_entry(anime: &Anime, status: ListStatus) -> ListEntry {
    change_status(&ListEntry::new(anime.id), None, status, anime)
}

/// Convenience for callers holding only an id.
pub fn blank_entry(id: AnimeId) -> ListEntry {
    ListEntry::new(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: FuzzyDate = FuzzyDate::new(2024, 5, 20);

    fn show(total: Option<u32>) -> Anime {
        Anime {
            id: AnimeId(7),
            episodes: total,
            ..Anime::default()
        }
    }

    #[test]
    fn first_episode_starts_watching() {
        let e = entry_with_episode_watched(&show(Some(12)), None, 1, TODAY);
        assert_eq!(e.status, ListStatus::Current);
        assert_eq!(e.progress, 1);
        assert_eq!(e.started_at, TODAY);
        assert!(e.completed_at.is_empty());
        assert_eq!(e.anime_id, AnimeId(7));
    }

    #[test]
    fn planning_becomes_current_and_keeps_existing_start() {
        let mut p = ListEntry::new(AnimeId(7));
        p.started_at = FuzzyDate::new(2020, 1, 1);
        let e = entry_with_episode_watched(&show(Some(12)), Some(&p), 1, TODAY);
        assert_eq!(e.status, ListStatus::Current);
        assert_eq!(e.started_at, FuzzyDate::new(2020, 1, 1));
        // start date only set at episode 1
        let e = entry_with_episode_watched(
            &show(Some(12)),
            Some(&ListEntry::new(AnimeId(7))),
            3,
            TODAY,
        );
        assert!(e.started_at.is_empty());
    }

    #[test]
    fn final_episode_completes() {
        let mut cur = ListEntry::new(AnimeId(7));
        cur.status = ListStatus::Current;
        cur.progress = 11;
        let e = entry_with_episode_watched(&show(Some(12)), Some(&cur), 12, TODAY);
        assert_eq!(e.status, ListStatus::Completed);
        assert_eq!(e.completed_at, TODAY);
        assert_eq!(e.repeat, 0);
        // existing completion date is kept
        cur.completed_at = FuzzyDate::new(2019, 2, 2);
        let e = entry_with_episode_watched(&show(Some(12)), Some(&cur), 12, TODAY);
        assert_eq!(e.completed_at, FuzzyDate::new(2019, 2, 2));
    }

    #[test]
    fn single_episode_movie_starts_and_completes() {
        let e = entry_with_episode_watched(&show(Some(1)), None, 1, TODAY);
        assert_eq!(e.status, ListStatus::Completed);
        assert_eq!(e.started_at, TODAY);
        assert_eq!(e.completed_at, TODAY);
    }

    #[test]
    fn unknown_total_never_completes() {
        let e = entry_with_episode_watched(&show(None), None, 50, TODAY);
        assert_eq!(e.status, ListStatus::Current);
        assert!(e.completed_at.is_empty());
        let e = entry_with_episode_watched(&show(Some(0)), None, 0, TODAY);
        assert_eq!(e.status, ListStatus::Current);
    }

    #[test]
    fn rewatch_flow() {
        let mut c = ListEntry::new(AnimeId(7));
        c.status = ListStatus::Repeating;
        c.repeat = 1;
        c.completed_at = FuzzyDate::new(2020, 1, 1);
        // mid-rewatch stays Repeating
        let e = entry_with_episode_watched(&show(Some(12)), Some(&c), 5, TODAY);
        assert_eq!(e.status, ListStatus::Repeating);
        assert_eq!(e.repeat, 1);
        // finishing the rewatch
        let e = entry_with_episode_watched(&show(Some(12)), Some(&c), 12, TODAY);
        assert_eq!(e.status, ListStatus::Completed);
        assert_eq!(e.repeat, 2);
        assert_eq!(e.completed_at, FuzzyDate::new(2020, 1, 1));
    }

    #[test]
    fn dropped_paused_completed_go_back_to_current() {
        for s in [
            ListStatus::Dropped,
            ListStatus::Paused,
            ListStatus::Completed,
        ] {
            let mut c = ListEntry::new(AnimeId(7));
            c.status = s;
            let e = entry_with_episode_watched(&show(Some(12)), Some(&c), 4, TODAY);
            assert_eq!(e.status, ListStatus::Current);
        }
    }

    #[test]
    fn pending_delete_entry_restarts_fresh() {
        let mut c = ListEntry::new(AnimeId(7));
        c.pending_delete = true;
        c.score = 90;
        c.remote_id = Some(crate::EntryId(5));
        let e = entry_with_episode_watched(&show(Some(12)), Some(&c), 1, TODAY);
        assert_eq!(e.score, 0);
        assert!(!e.pending_delete);
        assert_eq!(e.remote_id, None);
    }

    #[test]
    fn dialog_status_and_rewatch() {
        let a = show(Some(12));
        let mut orig = ListEntry::new(AnimeId(7));
        orig.status = ListStatus::Current;
        orig.progress = 5;
        let d = change_status(&orig, Some(orig.status), ListStatus::Completed, &a);
        assert_eq!(d.progress, 12);
        // already completed: progress untouched
        let mut done = orig.clone();
        done.status = ListStatus::Completed;
        done.progress = 12;
        assert_eq!(
            change_status(
                &done,
                Some(ListStatus::Completed),
                ListStatus::Completed,
                &a
            )
            .progress,
            12
        );
        // unknown total: untouched
        assert_eq!(
            change_status(
                &orig,
                Some(ListStatus::Current),
                ListStatus::Completed,
                &show(None)
            )
            .progress,
            5
        );
        // rewatch on completed entry resets progress
        let on = toggle_rewatching(&done, &done, true);
        assert_eq!((on.status, on.progress), (ListStatus::Repeating, 0));
        // unchecking restores
        let off = toggle_rewatching(&on, &done, false);
        assert_eq!((off.status, off.progress), (ListStatus::Completed, 12));
        // edited progress is not reset
        let mut edited = done.clone();
        edited.progress = 3;
        assert_eq!(toggle_rewatching(&edited, &done, true).progress, 3);
        // original already repeating -> uncheck goes to Current
        let mut rep = orig.clone();
        rep.status = ListStatus::Repeating;
        assert_eq!(
            toggle_rewatching(&rep, &rep, false).status,
            ListStatus::Current
        );
        assert_eq!(new_entry(&a, ListStatus::Completed).progress, 12);
        assert_eq!(new_entry(&a, ListStatus::Planning).progress, 0);
    }

    #[test]
    fn diff_and_dirty() {
        let old = ListEntry::new(AnimeId(7));
        let mut new = old.clone();
        new.progress = 3;
        new.notes = "hi".into();
        let p = EntryPatch::from_diff(Some(&old), &new);
        assert_eq!(p.dirty(), DirtyFields::PROGRESS | DirtyFields::NOTES);
        assert!(EntryPatch::from_diff(Some(&old), &old).is_empty());
        // add always carries status
        let p = EntryPatch::from_diff(None, &old);
        assert_eq!(p.dirty(), DirtyFields::STATUS);
        // clearing a date is a change
        let mut with = old.clone();
        with.started_at = TODAY;
        let cleared = EntryPatch::from_diff(Some(&with), &old);
        assert_eq!(cleared.dirty(), DirtyFields::STARTED);
        assert_eq!(cleared.started_at, Some(FuzzyDate::EMPTY));
    }

    #[test]
    fn merge_and_apply() {
        let mut a = EntryPatch {
            progress: Some(3),
            score: Some(50),
            ..Default::default()
        };
        let b = EntryPatch {
            progress: Some(4),
            status: Some(ListStatus::Current),
            ..Default::default()
        };
        a.merge(&b);
        assert_eq!(a.progress, Some(4));
        assert_eq!(a.score, Some(50));
        assert_eq!(
            a.dirty(),
            DirtyFields::PROGRESS | DirtyFields::SCORE | DirtyFields::STATUS
        );
        let mut e = ListEntry::new(AnimeId(1));
        a.apply_to(&mut e);
        assert_eq!(
            (e.progress, e.score, e.status),
            (4, 50, ListStatus::Current)
        );
        let r = a.restricted(DirtyFields::SCORE);
        assert_eq!(r.dirty(), DirtyFields::SCORE);
    }

    #[test]
    fn from_entry_and_server_merge() {
        let mut local = ListEntry::new(AnimeId(1));
        local.progress = 5;
        local.score = 80;
        let p = EntryPatch::from_entry(&local, DirtyFields::PROGRESS);
        assert_eq!(p.progress, Some(5));
        assert_eq!(p.score, None);
        let mut server = ListEntry::new(AnimeId(1));
        server.remote_id = Some(crate::EntryId(99));
        server.progress = 4;
        server.score = 60;
        server.updated_at = 10;
        local.updated_at = 5;
        let m = merge_server_entry(&local, &server, DirtyFields::PROGRESS);
        assert_eq!(m.progress, 5); // edited while in flight
        assert_eq!(m.score, 60); // server wins elsewhere
        assert_eq!(m.remote_id, Some(crate::EntryId(99))); // adopts server id
        assert_eq!(m.updated_at, 10);
    }

    #[test]
    fn serde_forms() {
        let d = DirtyFields::PROGRESS | DirtyFields::NOTES;
        let j = serde_json::to_string(&d).unwrap();
        assert_eq!(serde_json::from_str::<DirtyFields>(&j).unwrap(), d);
        let p = EntryPatch {
            progress: Some(1),
            ..Default::default()
        };
        assert_eq!(serde_json::to_string(&p).unwrap(), r#"{"progress":1}"#);
        assert_eq!(
            serde_json::from_str::<EntryPatch>("{}").unwrap(),
            EntryPatch::default()
        );
        assert_eq!(blank_entry(AnimeId(2)).anime_id, AnimeId(2));
    }
}
