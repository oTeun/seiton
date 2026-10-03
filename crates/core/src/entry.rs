//! The user's list entry for one anime.

use crate::date::FuzzyDate;
use crate::enums::{ListGroup, ListStatus};
use crate::ids::{AnimeId, EntryId};
use serde::{Deserialize, Serialize};

/// Local copy of an AniList `MediaList` entry. Score is always 0-100 (`0` = unscored).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListEntry {
    pub anime_id: AnimeId,
    /// Server-side entry id; `None` until the entry has been created on AniList.
    #[serde(default)]
    pub remote_id: Option<EntryId>,
    pub status: ListStatus,
    #[serde(default)]
    pub progress: u32,
    #[serde(default)]
    pub score: u8,
    /// Times rewatched (AniList `repeat`).
    #[serde(default)]
    pub repeat: u32,
    #[serde(default)]
    pub started_at: FuzzyDate,
    #[serde(default)]
    pub completed_at: FuzzyDate,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub private: bool,
    /// Unix seconds of the last modification (0 = never).
    #[serde(default)]
    pub updated_at: i64,
    /// Removal queued locally but not yet sent. Counts as "not in list".
    #[serde(default)]
    pub pending_delete: bool,
}

impl ListEntry {
    /// Fresh entry (Planning, nothing watched).
    pub fn new(anime_id: AnimeId) -> Self {
        Self {
            anime_id,
            remote_id: None,
            status: ListStatus::Planning,
            progress: 0,
            score: 0,
            repeat: 0,
            started_at: FuzzyDate::EMPTY,
            completed_at: FuzzyDate::EMPTY,
            notes: String::new(),
            private: false,
            updated_at: 0,
            pending_delete: false,
        }
    }

    /// Taiga-facing group (rewatching shows under Watching).
    pub fn group(&self) -> ListGroup {
        self.status.group()
    }

    pub fn is_rewatching(&self) -> bool {
        self.status.is_rewatching()
    }
}

/// True if the entry exists and is not pending removal (Taiga `isInList`).
pub fn is_in_list(entry: Option<&ListEntry>) -> bool {
    entry.is_some_and(|e| !e.pending_delete)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_in_list() {
        let mut e = ListEntry::new(AnimeId(1));
        assert_eq!(e.status, ListStatus::Planning);
        assert!(is_in_list(Some(&e)));
        assert!(!is_in_list(None));
        e.pending_delete = true;
        assert!(!is_in_list(Some(&e)));
        e.status = ListStatus::Repeating;
        assert!(e.is_rewatching());
        assert_eq!(e.group(), ListGroup::Watching);
    }

    #[test]
    fn serde_tolerates_missing_fields() {
        let e: ListEntry = serde_json::from_str(r#"{"anime_id":5,"status":"CURRENT"}"#).unwrap();
        assert_eq!(e.progress, 0);
        assert_eq!(e.status, ListStatus::Current);
        let back: ListEntry = serde_json::from_str(&serde_json::to_string(&e).unwrap()).unwrap();
        assert_eq!(back, e);
    }
}
