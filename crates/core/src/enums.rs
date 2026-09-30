//! Enumerations. Serde names match AniList's GraphQL enum values.

use serde::{Deserialize, Serialize};

macro_rules! str_enum {
    ($name:ident { $($variant:ident => $s:literal),+ $(,)? }) => {
        impl $name {
            /// All variants in declaration order.
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            /// AniList enum string.
            pub const fn as_str(self) -> &'static str {
                match self { $($name::$variant => $s),+ }
            }

            /// Parse an AniList enum string (exact match).
            pub fn from_anilist(s: &str) -> Option<Self> {
                match s { $($s => Some($name::$variant),)+ _ => None }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl std::str::FromStr for $name {
            type Err = ();
            fn from_str(s: &str) -> Result<Self, ()> {
                Self::from_anilist(s).ok_or(())
            }
        }
    };
}
pub(crate) use str_enum;

/// AniList `MediaFormat` (anime subset).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum MediaFormat {
    #[serde(rename = "TV")]
    Tv,
    #[serde(rename = "TV_SHORT")]
    TvShort,
    #[serde(rename = "MOVIE")]
    Movie,
    #[serde(rename = "SPECIAL")]
    Special,
    #[serde(rename = "OVA")]
    Ova,
    #[serde(rename = "ONA")]
    Ona,
    #[serde(rename = "MUSIC")]
    Music,
}
str_enum!(MediaFormat {
    Tv => "TV", TvShort => "TV_SHORT", Movie => "MOVIE", Special => "SPECIAL",
    Ova => "OVA", Ona => "ONA", Music => "MUSIC",
});

impl MediaFormat {
    /// Taiga collapses TV_SHORT into TV.
    pub fn is_tv(self) -> bool {
        matches!(self, MediaFormat::Tv | MediaFormat::TvShort)
    }
}

/// AniList `MediaStatus`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AiringStatus {
    Finished,
    Releasing,
    NotYetReleased,
    Cancelled,
    Hiatus,
}
str_enum!(AiringStatus {
    Finished => "FINISHED", Releasing => "RELEASING", NotYetReleased => "NOT_YET_RELEASED",
    Cancelled => "CANCELLED", Hiatus => "HIATUS",
});

/// AniList `MediaListStatus`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ListStatus {
    Current,
    Planning,
    Completed,
    Dropped,
    Paused,
    /// Rewatching. Taiga models this as `Watching` + a `rewatching` flag.
    Repeating,
}
str_enum!(ListStatus {
    Current => "CURRENT", Planning => "PLANNING", Completed => "COMPLETED",
    Dropped => "DROPPED", Paused => "PAUSED", Repeating => "REPEATING",
});

/// Taiga-facing list grouping (sidebar/tab order: Watching, Completed, Paused, Dropped, Planning).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ListGroup {
    Watching,
    Completed,
    Paused,
    Dropped,
    Planning,
}

impl ListGroup {
    pub const ALL: [ListGroup; 5] = [
        ListGroup::Watching,
        ListGroup::Completed,
        ListGroup::Paused,
        ListGroup::Dropped,
        ListGroup::Planning,
    ];

    /// Display name (Taiga: Watching / Completed / Paused / Dropped / Planning).
    pub const fn name(self) -> &'static str {
        match self {
            ListGroup::Watching => "Watching",
            ListGroup::Completed => "Completed",
            ListGroup::Paused => "Paused",
            ListGroup::Dropped => "Dropped",
            ListGroup::Planning => "Planning",
        }
    }

    /// Canonical AniList status to use when moving an entry into this group.
    pub const fn status(self) -> ListStatus {
        match self {
            ListGroup::Watching => ListStatus::Current,
            ListGroup::Completed => ListStatus::Completed,
            ListGroup::Paused => ListStatus::Paused,
            ListGroup::Dropped => ListStatus::Dropped,
            ListGroup::Planning => ListStatus::Planning,
        }
    }
}

impl ListStatus {
    /// Taiga grouping: rewatching shows under Watching.
    pub const fn group(self) -> ListGroup {
        match self {
            ListStatus::Current | ListStatus::Repeating => ListGroup::Watching,
            ListStatus::Completed => ListGroup::Completed,
            ListStatus::Paused => ListGroup::Paused,
            ListStatus::Dropped => ListGroup::Dropped,
            ListStatus::Planning => ListGroup::Planning,
        }
    }

    /// True for `Repeating` (Taiga's `rewatching` flag).
    pub const fn is_rewatching(self) -> bool {
        matches!(self, ListStatus::Repeating)
    }
}

/// Which title the UI prefers (Taiga `TitleLanguage`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TitleLanguage {
    #[default]
    Romaji,
    English,
    Native,
}

/// Age rating. AniList only exposes `isAdult`, so only `R18`/`Unknown` are produced by sync.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum AgeRating {
    #[default]
    Unknown,
    G,
    PG,
    PG13,
    R17,
    R18,
}

impl AgeRating {
    pub fn from_is_adult(is_adult: bool) -> Self {
        if is_adult {
            AgeRating::R18
        } else {
            AgeRating::Unknown
        }
    }

    pub fn is_adult(self) -> bool {
        self == AgeRating::R18
    }

    pub const fn name(self) -> &'static str {
        match self {
            AgeRating::Unknown => "Unknown",
            AgeRating::G => "G",
            AgeRating::PG => "PG",
            AgeRating::PG13 => "PG-13",
            AgeRating::R17 => "R-17+",
            AgeRating::R18 => "R+ (Adult)",
        }
    }
}

/// AniList `MediaRelation`. Unknown values deserialize to `Other`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RelationType {
    Adaptation,
    Prequel,
    Sequel,
    Parent,
    SideStory,
    Character,
    Summary,
    Alternative,
    SpinOff,
    Source,
    Compilation,
    Contains,
    #[serde(other)]
    Other,
}

impl RelationType {
    /// Prequel/sequel edges (the ones media-tree walks follow).
    pub fn is_sequel_or_prequel(self) -> bool {
        matches!(self, RelationType::Prequel | RelationType::Sequel)
    }

    pub const fn name(self) -> &'static str {
        match self {
            RelationType::Adaptation => "Adaptation",
            RelationType::Prequel => "Prequel",
            RelationType::Sequel => "Sequel",
            RelationType::Parent => "Parent story",
            RelationType::SideStory => "Side story",
            RelationType::Character => "Character",
            RelationType::Summary => "Summary",
            RelationType::Alternative => "Alternative",
            RelationType::SpinOff => "Spin-off",
            RelationType::Source => "Source",
            RelationType::Compilation => "Compilation",
            RelationType::Contains => "Contains",
            RelationType::Other => "Other",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anilist_strings_roundtrip() {
        for f in MediaFormat::ALL {
            assert_eq!(MediaFormat::from_anilist(f.as_str()), Some(*f));
            assert_eq!(
                serde_json::to_string(f).unwrap(),
                format!("\"{}\"", f.as_str())
            );
        }
        for s in ListStatus::ALL {
            assert_eq!(s.as_str().parse::<ListStatus>(), Ok(*s));
            assert_eq!(
                serde_json::from_str::<ListStatus>(&format!("\"{s}\"")).unwrap(),
                *s
            );
        }
        for s in AiringStatus::ALL {
            assert_eq!(
                serde_json::to_string(s).unwrap(),
                format!("\"{}\"", s.as_str())
            );
        }
        assert_eq!(MediaFormat::from_anilist("tv"), None);
        assert_eq!(MediaFormat::ALL.len(), 7);
    }

    #[test]
    fn repeating_groups_under_watching() {
        assert_eq!(ListStatus::Repeating.group(), ListGroup::Watching);
        assert_eq!(ListStatus::Current.group(), ListGroup::Watching);
        assert_eq!(ListStatus::Planning.group().name(), "Planning");
        assert!(ListStatus::Repeating.is_rewatching());
        for g in ListGroup::ALL {
            assert_eq!(g.status().group(), g);
        }
    }

    #[test]
    fn unknown_relation_is_other() {
        let r: RelationType = serde_json::from_str("\"SOMETHING_NEW\"").unwrap();
        assert_eq!(r, RelationType::Other);
        let r: RelationType = serde_json::from_str("\"SPIN_OFF\"").unwrap();
        assert_eq!(r, RelationType::SpinOff);
    }

    #[test]
    fn age_rating() {
        assert!(AgeRating::from_is_adult(true).is_adult());
        assert_eq!(AgeRating::from_is_adult(false), AgeRating::Unknown);
        assert!(MediaFormat::TvShort.is_tv());
        assert!(!MediaFormat::Ova.is_tv());
    }
}
