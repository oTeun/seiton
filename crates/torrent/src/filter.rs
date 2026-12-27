//! Taiga's feed filters (section 8), which decided what downloads before the Schedule did (#438).
//! Only read to carry over what they said ([`crate::carry`]): their types and the ones every
//! install had.

use crate::model::MediaId;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterAction {
    #[default]
    Discard,
    Select,
    Prefer,
    /// Seiton (#194): orders the selected releases of an episode by a number, never selects or
    /// skips.
    Rank,
}

/// Which way a Rank filter orders its number (#194).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RankOrder {
    #[default]
    Higher,
    Lower,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchMode {
    #[default]
    All,
    Any,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscardOption {
    #[default]
    Default,
    Deactivate,
    Hide,
}

/// Condition elements in Taiga enum order (also the editor combo order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Element {
    MetaId,
    MetaStatus,
    MetaType,
    MetaEpisodes,
    MetaDateStart,
    MetaDateEnd,
    UserNotes,
    UserStatus,
    LocalEpisodeAvailable,
    EpisodeTitle,
    EpisodeNumber,
    EpisodeVersion,
    EpisodeGroup,
    EpisodeVideoResolution,
    EpisodeVideoType,
    FileTitle,
    FileCategory,
    FileDescription,
    FileLink,
    FileSize,
    /// Seiton (#165): seeder count; unknown never matches.
    Seeders,
    /// Seiton (#165): feed source id (`nyaa`, `animetosho`, ...).
    Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Operator {
    Equals,
    NotEquals,
    IsGreaterThan,
    IsGreaterThanOrEqualTo,
    IsLessThan,
    IsLessThanOrEqualTo,
    BeginsWith,
    EndsWith,
    Contains,
    NotContains,
}

macro_rules! codes {
    ($t:ty { $($v:ident => $code:literal, $label:literal);+ $(;)? }) => {
        impl $t {
            pub const ALL: &'static [$t] = &[$(<$t>::$v),+];
            /// Shortcode used in storage and XML/JSON (Appendix B).
            pub fn shortcode(self) -> &'static str { match self { $(<$t>::$v => $code),+ } }
            /// UI label (Taiga `Translate*`).
            pub fn label(self) -> &'static str { match self { $(<$t>::$v => $label),+ } }
            /// Parse a shortcode (case-insensitive).
            pub fn from_shortcode(s: &str) -> Option<Self> {
                let s = s.trim().to_ascii_lowercase();
                Self::ALL.iter().copied().find(|v| v.shortcode() == s)
            }
        }
    };
}

codes!(FilterAction {
    Discard => "discard", "Skip matched items";
    Select => "select", "Select matched items";
    Prefer => "prefer", "Prefer matched items to similar ones";
    Rank => "rank", "Rank releases of the same episode";
});
codes!(RankOrder { Higher => "higher", "Higher first"; Lower => "lower", "Lower first" });
codes!(MatchMode { All => "all", "All conditions"; Any => "any", "Any condition" });
codes!(DiscardOption {
    Default => "default", "Default";
    Deactivate => "deactivate", "Dim skipped items";
    Hide => "hide", "Hide skipped items";
});
codes!(Element {
    MetaId => "meta_id", "Anime ID";
    MetaStatus => "meta_status", "Anime airing status";
    MetaType => "meta_type", "Anime type";
    MetaEpisodes => "meta_episodes", "Anime episode count";
    MetaDateStart => "meta_date_start", "Anime date started";
    MetaDateEnd => "meta_date_end", "Anime date ended";
    UserNotes => "user_tags", "Anime notes";
    UserStatus => "user_status", "Anime watching status";
    LocalEpisodeAvailable => "local_episode_available", "Episode availability";
    EpisodeTitle => "episode_title", "Episode title";
    EpisodeNumber => "episode_number", "Episode number";
    EpisodeVersion => "episode_version", "Episode version";
    EpisodeGroup => "episode_group", "Episode fansub group";
    EpisodeVideoResolution => "episode_video_resolution", "Episode video resolution";
    EpisodeVideoType => "episode_video_type", "Episode video type";
    FileTitle => "file_title", "File name";
    FileCategory => "file_category", "File category";
    FileDescription => "file_description", "File description";
    FileLink => "file_link", "File link";
    FileSize => "file_size", "File size";
    Seeders => "seeders", "Seeders";
    Source => "source", "Source";
});
codes!(Operator {
    Equals => "equals", "is";
    NotEquals => "notequals", "is not";
    IsGreaterThan => "gt", "is greater than";
    IsGreaterThanOrEqualTo => "ge", "is greater than or equal to";
    IsLessThan => "lt", "is less than";
    IsLessThanOrEqualTo => "le", "is less than or equal to";
    BeginsWith => "beginswith", "begins with";
    EndsWith => "endswith", "ends with";
    Contains => "contains", "contains";
    NotContains => "notcontains", "does not contain";
});

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Condition {
    pub element: Element,
    pub op: Operator,
    pub value: String,
}

impl Condition {
    pub fn new(element: Element, op: Operator, value: impl Into<String>) -> Self {
        Condition {
            element,
            op,
            value: value.into(),
        }
    }
}

/// What a Rank filter orders by (#194); unused by the other actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RankBy {
    pub element: Element,
    pub order: RankOrder,
}

impl Default for RankBy {
    fn default() -> Self {
        RankBy {
            element: Element::EpisodeVideoResolution,
            order: RankOrder::Higher,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filter {
    /// Database id (0 = not stored yet).
    pub id: i64,
    pub name: String,
    pub enabled: bool,
    pub action: FilterAction,
    pub match_mode: MatchMode,
    pub option: DiscardOption,
    /// Scope; empty = all items.
    pub anime_ids: Vec<MediaId>,
    pub conditions: Vec<Condition>,
    #[serde(default)]
    pub rank: RankBy,
}

impl Default for Filter {
    fn default() -> Self {
        Filter {
            id: 0,
            name: String::new(),
            enabled: true,
            action: FilterAction::Discard,
            match_mode: MatchMode::All,
            option: DiscardOption::Default,
            anime_ids: Vec::new(),
            conditions: Vec::new(),
            rank: RankBy::default(),
        }
    }
}

// ---- presets ----------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterPreset {
    pub description: String,
    pub filter: Filter,
    pub is_default: bool,
}

fn preset(
    name: &str,
    desc: &str,
    action: FilterAction,
    m: MatchMode,
    option: DiscardOption,
    default: bool,
    conds: Vec<Condition>,
) -> FilterPreset {
    FilterPreset {
        description: desc.into(),
        is_default: default,
        filter: Filter {
            name: name.into(),
            action,
            match_mode: m,
            option,
            conditions: conds,
            ..Filter::default()
        },
    }
}

/// Taiga `InitializePresets`, in table order.
pub fn presets() -> Vec<FilterPreset> {
    use DiscardOption as O;
    use Element as E;
    use FilterAction as A;
    use MatchMode as M;
    use Operator as Op;
    let c = |e, o, v: &str| Condition::new(e, o, v);
    let bad: Vec<Condition> = ["AVI", "DIVX", "LQ", "RMVB", "SD", "WMV", "XVID"]
        .into_iter()
        .map(|v| c(E::EpisodeVideoType, Op::Contains, v))
        .collect();
    vec![
        preset(
            "[Show] Anime",
            "Choose a preferred release group for an anime.",
            A::Prefer,
            M::All,
            O::Default,
            false,
            vec![c(E::EpisodeGroup, Op::Equals, "SubsPlease (change this)")],
        ),
        preset(
            "Skip bad video formats",
            "AVI, DIVX, LQ, RMVB, SD, WMV, or XVID.",
            A::Discard,
            M::Any,
            O::Default,
            false,
            bad,
        ),
        preset(
            "Prefer newer versions",
            "Prefers v2+ releases when earlier versions exist.",
            A::Prefer,
            M::Any,
            O::Default,
            false,
            vec![c(E::EpisodeVersion, Op::IsGreaterThan, "1")],
        ),
        preset(
            "Select watching",
            "Selects anime you're watching.",
            A::Select,
            M::Any,
            O::Default,
            true,
            vec![c(E::UserStatus, Op::Equals, "1")],
        ),
        preset(
            "Select airing in Planning",
            "Selects airing anime on your Planning list.",
            A::Select,
            M::All,
            O::Default,
            true,
            vec![
                c(E::MetaStatus, Op::Equals, "2"),
                c(E::UserStatus, Op::Equals, "5"),
            ],
        ),
        preset(
            "Skip dropped",
            "Skips anime you've dropped.",
            A::Discard,
            M::All,
            O::Default,
            true,
            vec![c(E::UserStatus, Op::Equals, "4")],
        ),
        preset(
            "Skip and dim anime not in list",
            "Skips anime not on your list.",
            A::Discard,
            M::Any,
            O::Deactivate,
            true,
            vec![c(E::UserStatus, Op::Equals, "0")],
        ),
        preset(
            "Skip watched and downloaded",
            "Skips episodes already watched or in your library.",
            A::Discard,
            M::Any,
            O::Default,
            true,
            vec![
                c(E::EpisodeNumber, Op::IsLessThanOrEqualTo, "%watched%"),
                c(E::LocalEpisodeAvailable, Op::Equals, "True"),
            ],
        ),
        ranked(
            preset(
                "Prefer high-resolution files",
                "Picks the highest resolution when multiple releases exist.",
                A::Rank,
                M::All,
                O::Default,
                true,
                vec![],
            ),
            E::EpisodeVideoResolution,
        ),
        ranked(
            preset(
                "Prefer well-seeded files",
                "Picks the release with the most seeders when filters tie.",
                A::Rank,
                M::All,
                O::Default,
                false,
                vec![],
            ),
            E::Seeders,
        ),
    ]
}

/// A Rank preset ordering by `element`, highest first (#194).
fn ranked(mut p: FilterPreset, element: Element) -> FilterPreset {
    p.filter.rank = RankBy {
        element,
        order: RankOrder::Higher,
    };
    p
}

/// The six filters every install started with (presets 5-10).
#[cfg(test)]
pub fn default_filters() -> Vec<Filter> {
    presets()
        .into_iter()
        .filter(|p| p.is_default)
        .map(|p| p.filter)
        .collect()
}
