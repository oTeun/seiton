//! Identifier newtypes.

use serde::{Deserialize, Serialize};
use std::fmt;

/// AniList media id (the only id space Seiton uses).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct AnimeId(pub u32);

/// AniList `MediaList` entry id (server side). Absent locally until first synced.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct EntryId(pub u64);

impl AnimeId {
    /// AniList page URL.
    pub fn anilist_url(self) -> String {
        format!("https://anilist.co/anime/{}", self.0)
    }
}

impl fmt::Display for AnimeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl fmt::Display for EntryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl From<u32> for AnimeId {
    fn from(v: u32) -> Self {
        Self(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_and_serde() {
        assert_eq!(AnimeId(1535).anilist_url(), "https://anilist.co/anime/1535");
        assert_eq!(serde_json::to_string(&AnimeId(7)).unwrap(), "7");
        assert_eq!(serde_json::from_str::<EntryId>("9").unwrap(), EntryId(9));
    }
}
