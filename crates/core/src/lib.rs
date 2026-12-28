//! seiton-core: pure data model (DATA-02) and logic for Seiton (no IO, no async, no UI).
//!
//! All "now"/"today" inputs are passed in explicitly (unix seconds, or a [`FuzzyDate`] in
//! Japan time via [`jst_today`]) so every function here is deterministic and unit-testable.
#![cfg_attr(test, allow(clippy::field_reassign_with_default, clippy::useless_vec))]

pub mod anime;
pub mod batch;
pub mod date;
pub mod edit;
pub mod entry;
pub mod enums;
pub mod episodes;
pub mod export;
pub mod filter;
pub mod format;
pub mod fuzzy;
pub mod html;
pub mod ids;
pub mod links;
pub mod preview;
pub mod query;
pub mod schedule;
pub mod score;
pub mod season;
pub mod season_review;
pub mod selection;
pub mod stats;

pub use anime::{Anime, AnimeUserSettings, NextAiring, Relation, Tag, Titles, Trailer};
pub use date::{FuzzyDate, jst_today};
pub use edit::{DirtyFields, EntryPatch, entry_with_episode_watched};
pub use entry::ListEntry;
pub use enums::{
    AgeRating, AiringStatus, ListGroup, ListStatus, MediaFormat, RelationType, TitleLanguage,
};
pub use ids::{AnimeId, EntryId};
pub use score::ScoreFormat;
pub use season::{Season, SeasonName, SeasonSelector};

/// Highest plausible episode count (Taiga `kMaxEpisodeCount`).
pub const MAX_EPISODE_COUNT: u32 = 1900;
/// Internal score scale maximum (AniList POINT_100).
pub const SCORE_MAX: u8 = 100;
