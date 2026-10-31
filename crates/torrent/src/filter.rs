//! Taiga's feed filter engine (section 8): elements, operators, actions, the two filter passes,
//! weak/strong preferences, presets and the fansub/discard helpers.

use crate::format::{FieldMap, replace, translate_number};
use crate::model::{
    AnimeLookup, AnimeView, Decision, ExaminedItem, FilterTrace, ItemState, MediaId,
};
use crate::util::{atoi, cmp_ignore_case_n, find_ci, parse_size, resolution_height};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::HashMap;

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

impl Element {
    /// Operators offered by the condition editor (8.4).
    pub fn operators(self) -> &'static [Operator] {
        use Element::*;
        use Operator::*;
        match self {
            FileSize | MetaId | EpisodeNumber | MetaDateStart | MetaDateEnd | MetaEpisodes
            | Seeders => &[
                Equals,
                NotEquals,
                IsGreaterThan,
                IsGreaterThanOrEqualTo,
                IsLessThan,
                IsLessThanOrEqualTo,
            ],
            FileCategory | LocalEpisodeAvailable | MetaStatus | MetaType | UserStatus => {
                &[Equals, NotEquals]
            }
            UserNotes | EpisodeTitle | EpisodeGroup | EpisodeVideoType | FileTitle
            | FileDescription | FileLink | Source => &[
                Equals,
                NotEquals,
                BeginsWith,
                EndsWith,
                Contains,
                NotContains,
            ],
            EpisodeVersion | EpisodeVideoResolution => Operator::ALL,
        }
    }

    /// The number fields a Rank filter can order by (#194).
    pub const RANKABLE: &'static [Element] = &[
        Element::EpisodeVideoResolution,
        Element::EpisodeVersion,
        Element::Seeders,
        Element::FileSize,
    ];

    fn is_numeric(self) -> bool {
        use Element::*;
        matches!(
            self,
            FileSize
                | MetaId
                | MetaEpisodes
                | MetaStatus
                | MetaType
                | UserStatus
                | EpisodeNumber
                | EpisodeVersion
                | LocalEpisodeAvailable
                | Seeders
        )
    }
}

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

impl Filter {
    /// Select and Rank filters always use the Default option (`ChangeAction`).
    pub fn normalized(mut self) -> Self {
        if matches!(self.action, FilterAction::Select | FilterAction::Rank) {
            self.option = DiscardOption::Default;
        }
        if self.name.trim().is_empty() {
            self.name = "New Filter".into();
        }
        self
    }
    /// "Applies to" column text.
    pub fn applies_to(&self) -> String {
        if self.anime_ids.is_empty() {
            "All".into()
        } else {
            format!("{} anime", self.anime_ids.len())
        }
    }
}

// ---- evaluation (8.3-8.5) ---------------------------------------------------------------

/// Taiga format variables for one examined item (20.3).
pub fn item_fields(item: &ExaminedItem, anime: Option<&AnimeView>, user: &str) -> FieldMap {
    let mut m = FieldMap::new();
    let mut set = |k: &str, v: Option<String>| {
        m.insert(k.to_string(), v);
    };
    let p = &item.parsed;
    set(
        "title",
        Some(anime.map_or_else(|| p.title.clone(), |a| a.preferred_title.clone())),
    );
    set("watched", translate_number(anime.map(|a| a.last_watched)));
    set(
        "total",
        translate_number(anime.and_then(|a| a.episode_count)),
    );
    set(
        "score",
        Some(
            anime
                .filter(|a| a.score > 0)
                .map_or_else(String::new, |a| a.score.to_string()),
        ),
    );
    set(
        "season",
        Some(anime.map_or_else(String::new, |a| {
            if a.date_start.year == 0 {
                "Unknown".into()
            } else {
                let s = seiton_core::Season::from_date(&a.date_start);
                match s.name {
                    Some(n) => format!("{} {}", n.label(), s.year),
                    None => s.year.to_string(),
                }
            }
        })),
    );
    set(
        "id",
        Some(anime.map_or_else(String::new, |a| a.id.0.to_string())),
    );
    set(
        "image",
        Some(anime.and_then(|a| a.cover_url.clone()).unwrap_or_default()),
    );
    set(
        "status",
        Some(anime.map_or_else(String::new, |a| (a.my_status as u8).to_string())),
    );
    set(
        "rewatching",
        Some(
            anime
                .and_then(|a| a.list_status)
                .map_or_else(String::new, |s| {
                    if s.is_rewatching() {
                        "1".into()
                    } else {
                        "0".into()
                    }
                }),
        ),
    );
    set(
        "notes",
        Some(anime.map_or_else(String::new, |a| a.notes.clone())),
    );
    set(
        "animeurl",
        Some(anime.map_or_else(String::new, |a| {
            format!("https://anilist.co/anime/{}", a.id.0)
        })),
    );
    set("name", Some(p.episode_title.clone()));
    let high = item.episode_range().1;
    set(
        "episode",
        Some(if p.episode_numbers.is_empty() {
            String::new()
        } else {
            high.to_string()
        }),
    );
    set("version", Some(p.release_version.to_string()));
    set("group", Some(p.release_group.clone()));
    set("resolution", Some(p.video_resolution.clone()));
    set("video", Some(p.video_terms_text()));
    set("audio", Some(p.audio_terms.join(" ")));
    set("checksum", Some(p.file_checksum.clone()));
    set("file", Some(p.file_name_with_extension()));
    set("folder", Some(String::new()));
    set("user", Some(user.to_string()));
    set("playstatus", Some("stopped".into()));
    set("manual", None);
    m
}

fn date_text(d: seiton_core::FuzzyDate) -> String {
    format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)
}

/// The left-hand side string of a condition (8.3).
pub fn element_string(
    el: Element,
    item: &ExaminedItem,
    anime: Option<&AnimeView>,
    lookup: &dyn AnimeLookup,
) -> String {
    use Element::*;
    let p = &item.parsed;
    match el {
        MetaId => anime.map_or(0, |a| a.id.0).to_string(),
        MetaStatus => (anime.map_or(0, |a| a.airing_status as u8)).to_string(),
        MetaType => (anime.map_or(0, |a| a.series_type as u8)).to_string(),
        MetaEpisodes => anime.map_or_else(String::new, |a| {
            a.episode_count.map_or(-1, i64::from).to_string()
        }),
        MetaDateStart => anime.map_or_else(String::new, |a| date_text(a.date_start)),
        MetaDateEnd => anime.map_or_else(String::new, |a| date_text(a.date_end)),
        UserNotes => anime.map_or_else(String::new, |a| a.notes.clone()),
        UserStatus => (anime.map_or(0, |a| a.my_status as u8)).to_string(),
        LocalEpisodeAvailable => anime.map_or_else(String::new, |a| {
            let ep = item.episode_range().1.max(1);
            if lookup.is_episode_available(a.id, ep) {
                "1".into()
            } else {
                "0".into()
            }
        }),
        EpisodeTitle => p.title.clone(),
        EpisodeNumber => {
            if p.episode_numbers.first().is_none_or(|&n| n == 0) {
                anime.map_or_else(String::new, |a| {
                    a.episode_count.map_or(-1, i64::from).to_string()
                })
            } else {
                item.episode_range().1.to_string()
            }
        }
        EpisodeVersion => p.release_version.to_string(),
        EpisodeGroup => p.release_group.clone(),
        EpisodeVideoResolution => p.video_resolution.clone(),
        EpisodeVideoType => p.video_terms_text(),
        FileTitle => item.item.title.clone(),
        FileCategory => item.category.label().into(),
        FileDescription => item.item.description.clone(),
        FileLink => item.item.link.clone(),
        FileSize => item.item.size.to_string(),
        Seeders => item
            .item
            .seeders
            .map_or_else(String::new, |n| n.to_string()),
        Source => item.item.source_id.clone(),
    }
}

fn apply_op<T: Ord>(op: Operator, a: T, b: T) -> bool {
    match op {
        Operator::Equals => a == b,
        Operator::NotEquals => a != b,
        Operator::IsGreaterThan => a > b,
        Operator::IsGreaterThanOrEqualTo => a >= b,
        Operator::IsLessThan => a < b,
        Operator::IsLessThanOrEqualTo => a <= b,
        _ => false,
    }
}

/// Context for evaluating conditions.
pub struct EvalCtx<'a> {
    pub lookup: &'a dyn AnimeLookup,
    pub user: &'a str,
}

/// `EvaluateCondition` (8.5).
pub fn evaluate(c: &Condition, item: &ExaminedItem, ctx: &EvalCtx<'_>) -> bool {
    let anime = item.media_id.and_then(|id| ctx.lookup.anime(id));
    let element = element_string(c.element, item, anime, ctx.lookup);
    // Unknown seeders never match, so "Skip seeders < 5" keeps items whose feed has no count.
    if c.element == Element::Seeders && element.is_empty() {
        return false;
    }
    let value = if c.value.contains('%') || c.value.contains('$') {
        replace(&c.value, &item_fields(item, anime, ctx.user))
    } else {
        c.value.clone()
    };
    let is_numeric = c.element.is_numeric() && !element.is_empty() && !value.is_empty();
    use Operator::*;
    match c.op {
        Equals
        | NotEquals
        | IsGreaterThan
        | IsGreaterThanOrEqualTo
        | IsLessThan
        | IsLessThanOrEqualTo => {
            if c.element == Element::FileSize {
                let a: u64 = if element.bytes().all(|b| b.is_ascii_digit()) {
                    element.parse().unwrap_or(0)
                } else {
                    0
                };
                return apply_op(c.op, a, parse_size(&value));
            }
            if c.element == Element::EpisodeVideoResolution {
                return apply_op(c.op, video_height(item), resolution_height(&value));
            }
            if is_numeric {
                if matches!(c.op, Equals | NotEquals) && value.eq_ignore_ascii_case("True") {
                    return apply_op(c.op, atoi(&element), 1);
                }
                return apply_op(c.op, atoi(&element), atoi(&value));
            }
            if matches!(c.op, Equals | NotEquals) {
                let eq = element.len() == value.len() && element.eq_ignore_ascii_case(&value);
                return apply_op(c.op, eq, true);
            }
            apply_op(
                c.op,
                cmp_ignore_case_n(&element, &value, 260),
                Ordering::Equal,
            )
        }
        BeginsWith => element.starts_with(&value),
        EndsWith => element.ends_with(&value),
        Contains => find_ci(&element, &value) >= 0,
        NotContains => find_ci(&element, &value) == -1,
    }
}

/// Condition text for traces (`TranslateCondition`).
pub fn condition_text(c: &Condition, lookup: &dyn AnimeLookup) -> String {
    let value = match c.element {
        Element::MetaId => {
            if c.value.is_empty() {
                "(?)".into()
            } else {
                let id = MediaId(atoi(&c.value).max(0) as u32);
                match lookup.anime(id) {
                    Some(a) => format!("{} ({})", c.value, a.preferred_title),
                    None => format!("{} (?)", c.value),
                }
            }
        }
        Element::UserStatus => enum_label(&c.value, |n| {
            crate::model::MyStatus::ALL.get(n).map(|s| s.label())
        }),
        Element::MetaStatus => enum_label(&c.value, |n| {
            crate::model::SeriesStatus::ALL.get(n).map(|s| s.label())
        }),
        Element::MetaType => enum_label(&c.value, |n| {
            crate::model::SeriesType::ALL.get(n).map(|s| s.label())
        }),
        _ if c.value.is_empty() => "(empty)".into(),
        _ => c.value.clone(),
    };
    format!("{} {} \"{}\"", c.element.label(), c.op.label(), value)
}

fn enum_label(v: &str, f: impl Fn(usize) -> Option<&'static str>) -> String {
    let n = atoi(v);
    if n >= 0
        && let Some(l) = f(n as usize)
    {
        return l.into();
    }
    if v.is_empty() {
        "(empty)".into()
    } else {
        v.into()
    }
}

impl crate::model::MyStatus {
    pub const ALL: &'static [crate::model::MyStatus] = &[
        crate::model::MyStatus::NotInList,
        crate::model::MyStatus::Watching,
        crate::model::MyStatus::Completed,
        crate::model::MyStatus::OnHold,
        crate::model::MyStatus::Dropped,
        crate::model::MyStatus::PlanToWatch,
    ];
}
impl crate::model::SeriesStatus {
    pub const ALL: &'static [crate::model::SeriesStatus] = &[
        crate::model::SeriesStatus::Unknown,
        crate::model::SeriesStatus::FinishedAiring,
        crate::model::SeriesStatus::Airing,
        crate::model::SeriesStatus::NotYetAired,
    ];
}
impl crate::model::SeriesType {
    pub const ALL: &'static [crate::model::SeriesType] = &[
        crate::model::SeriesType::Unknown,
        crate::model::SeriesType::Tv,
        crate::model::SeriesType::Ova,
        crate::model::SeriesType::Movie,
        crate::model::SeriesType::Special,
        crate::model::SeriesType::Ona,
        crate::model::SeriesType::Music,
    ];
}

// ---- applying filters (8.6, 8.7) --------------------------------------------------------

fn matches(f: &Filter, item: &ExaminedItem, ctx: &EvalCtx<'_>) -> bool {
    match f.match_mode {
        MatchMode::All => f.conditions.iter().all(|c| evaluate(c, item, ctx)),
        MatchMode::Any => f.conditions.iter().any(|c| evaluate(c, item, ctx)),
    }
}

/// The filter's scope and conditions match `item`, whatever its action (the live match counts
/// in Settings > Torrents > Filters, 8.11.4).
pub fn filter_matches(f: &Filter, item: &ExaminedItem, ctx: &EvalCtx<'_>) -> bool {
    (f.anime_ids.is_empty() || item.media_id.is_some_and(|m| f.anime_ids.contains(&m)))
        && matches(f, item, ctx)
}

/// Trace note for a filter decision: first matching (Any) or first failing (All) condition.
fn trace_note(f: &Filter, item: &ExaminedItem, ctx: &EvalCtx<'_>) -> String {
    let c = match f.match_mode {
        MatchMode::Any => f.conditions.iter().find(|c| evaluate(c, item, ctx)),
        MatchMode::All => f.conditions.iter().find(|c| !evaluate(c, item, ctx)),
    };
    c.map(|c| condition_text(c, ctx.lookup)).unwrap_or_default()
}

/// How many enabled prefer filters `item` satisfies. Ranks the selected releases of one
/// episode (7.7a), so a 1080p or v2 release wins over one that only has more seeders.
pub fn prefer_score(filters: &[Filter], item: &ExaminedItem, ctx: &EvalCtx<'_>) -> usize {
    filters
        .iter()
        .filter(|f| f.enabled && f.action == FilterAction::Prefer)
        .filter(|f| {
            f.anime_ids.is_empty() || item.media_id.is_some_and(|m| f.anime_ids.contains(&m))
        })
        .filter(|f| matches(f, item, ctx))
        .count()
}

/// The enabled Rank filters, in list order: the order their values are compared in (#194).
pub fn rank_filters(filters: &[Filter]) -> impl Iterator<Item = &Filter> {
    filters
        .iter()
        .filter(|f| f.enabled && f.action == FilterAction::Rank)
}

/// `item`'s video height; a release whose title only says "4K" (a video term to the parser)
/// counts as 2160 (#194).
pub fn video_height(item: &ExaminedItem) -> u32 {
    match resolution_height(&item.parsed.video_resolution) {
        0 if item
            .parsed
            .video_terms
            .iter()
            .any(|t| t.eq_ignore_ascii_case("4k")) =>
        {
            2160
        }
        h => h,
    }
}

/// The number a Rank filter orders `item` by, before its direction; `None` when unknown.
pub fn rank_value(el: Element, item: &ExaminedItem) -> Option<i64> {
    let n = match el {
        Element::EpisodeVideoResolution => i64::from(video_height(item)),
        Element::EpisodeVersion => i64::from(item.parsed.release_version),
        Element::Seeders => return item.item.seeders.map(i64::from),
        Element::FileSize => i64::try_from(item.item.size).unwrap_or(i64::MAX),
        _ => return None,
    };
    (n > 0).then_some(n)
}

/// `item`'s value for every enabled Rank filter, in list order (#194). Higher is better: a
/// "Lower first" filter negates its number. `None` (ranks below every value) when the filter's
/// scope or conditions leave the item out, or the item has no such number.
pub fn rank_values(filters: &[Filter], item: &ExaminedItem, ctx: &EvalCtx<'_>) -> Vec<Option<i64>> {
    rank_filters(filters)
        .map(|f| {
            let applies = (f.anime_ids.is_empty()
                || item.media_id.is_some_and(|m| f.anime_ids.contains(&m)))
                && (f.conditions.is_empty() || matches(f, item, ctx));
            let v = rank_value(f.rank.element, item).filter(|_| applies)?;
            Some(match f.rank.order {
                RankOrder::Higher => v,
                RankOrder::Lower => -v,
            })
        })
        .collect()
}

/// Which identity checks of the weak-prefer sibling scan (8.7) a filter's own conditions
/// already constrain. A constrained check is skipped by the scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct SiblingMask {
    meta_id: bool,
    title: bool,
    number: bool,
    group: bool,
}

impl SiblingMask {
    fn of(f: &Filter) -> Self {
        let has = |e: Element| f.conditions.iter().any(|c| c.element == e);
        SiblingMask {
            meta_id: has(Element::MetaId),
            title: has(Element::EpisodeTitle),
            number: has(Element::EpisodeNumber),
            group: has(Element::EpisodeGroup),
        }
    }
}

fn valid_media(m: Option<MediaId>) -> bool {
    m.is_some_and(|m| m.0 > 0)
}

/// The identity part of `ApplyPreferenceFilter` (8.7): is `b` the same anime, episode and group
/// as `a`, ignoring the checks in `mask`?
fn same_release(mask: SiblingMask, a: &ExaminedItem, b: &ExaminedItem) -> bool {
    if !valid_media(a.media_id) && !valid_media(b.media_id) {
        if !mask.title && !a.parsed.title.eq_ignore_ascii_case(&b.parsed.title) {
            return false;
        }
    } else if !mask.meta_id && a.media_id != b.media_id {
        return false;
    }
    if !mask.number && a.parsed.episode_range() != b.parsed.episode_range() {
        return false;
    }
    mask.group
        || a.parsed
            .release_group
            .eq_ignore_ascii_case(&b.parsed.release_group)
}

/// Identity component of a sibling bucket key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum BucketIdent {
    /// Not part of the key: the filter constrains the meta id, so identified items match any
    /// item and only unidentified pairs compare titles (left to [`same_release`]).
    Any,
    Media(MediaId),
    /// Unidentified item, ASCII-lowercased parsed title.
    Title(String),
    /// Unidentified item when titles are not compared.
    Unidentified,
}

type BucketKey = (BucketIdent, Option<(u32, u32)>, Option<String>);

/// Weak-prefer sibling index (21.5): items bucketed by the identity fields the filter does not
/// constrain. Two items in different buckets never pass [`same_release`], so scanning one bucket
/// (and still running [`same_release`] on it) gives exactly the result of the full scan.
struct SiblingIndex {
    buckets: HashMap<BucketKey, Vec<usize>>,
}

impl SiblingIndex {
    fn key(mask: SiblingMask, it: &ExaminedItem) -> BucketKey {
        let ident = match (mask.meta_id, mask.title, it.media_id) {
            (true, _, _) => BucketIdent::Any,
            (false, _, Some(m)) if m.0 > 0 => BucketIdent::Media(m),
            (false, false, _) => BucketIdent::Title(it.parsed.title.to_ascii_lowercase()),
            (false, true, _) => BucketIdent::Unidentified,
        };
        let range = (!mask.number).then(|| it.parsed.episode_range());
        let group = (!mask.group).then(|| it.parsed.release_group.to_ascii_lowercase());
        (ident, range, group)
    }

    fn build(mask: SiblingMask, feed: &[ExaminedItem]) -> Self {
        let mut buckets: HashMap<BucketKey, Vec<usize>> = HashMap::new();
        for (j, it) in feed.iter().enumerate() {
            buckets.entry(Self::key(mask, it)).or_default().push(j);
        }
        SiblingIndex { buckets }
    }

    /// Candidate siblings of `it`, in feed order.
    fn candidates(&self, mask: SiblingMask, it: &ExaminedItem) -> Vec<usize> {
        self.buckets
            .get(&Self::key(mask, it))
            .cloned()
            .unwrap_or_default()
    }
}

struct Run<'a, 'b> {
    ctx: &'a EvalCtx<'b>,
    trace: bool,
    /// Sibling indices per mask; `None` = plain O(n^2) scan (reference path for tests).
    /// The identity fields never change during a filter pass, so they are built once.
    siblings: Option<HashMap<SiblingMask, SiblingIndex>>,
}

impl Run<'_, '_> {
    fn record(&self, f: &Filter, item: &mut ExaminedItem, matched: bool) {
        if self.trace {
            let note = trace_note(f, item, self.ctx);
            item.trace.push(FilterTrace {
                filter_id: f.id,
                filter_name: f.name.clone(),
                matched,
                resulting_state: item.state,
                note,
            });
        }
    }

    fn apply_filter(
        &self,
        f: &Filter,
        feed: &mut [ExaminedItem],
        i: usize,
        recursive: bool,
    ) -> bool {
        // Rank filters only order the selected releases afterwards (#194).
        if !f.enabled || f.action == FilterAction::Rank || feed[i].state.is_discarded() {
            return false;
        }
        if !f.anime_ids.is_empty() && !feed[i].media_id.is_some_and(|m| f.anime_ids.contains(&m)) {
            return false;
        }
        let matched = matches(f, &feed[i], self.ctx);
        match f.action {
            FilterAction::Discard => {
                if !matched {
                    return false;
                }
                feed[i].discard(f.option);
            }
            FilterAction::Select => {
                if !matched {
                    return false;
                }
                feed[i].state = ItemState::Selected;
            }
            FilterAction::Rank => return false,
            FilterAction::Prefer => {
                if recursive {
                    if !f.anime_ids.is_empty() {
                        if matched {
                            feed[i].state = ItemState::Selected;
                        } else {
                            feed[i].discard(f.option);
                        }
                    } else if !matched || !self.apply_preference_filter(f, feed, i) {
                        return false;
                    }
                } else {
                    if matched {
                        return false;
                    }
                    feed[i].discard(f.option);
                }
            }
        }
        feed[i].decision = Some(Decision::Filter {
            id: f.id,
            name: f.name.clone(),
        });
        self.record(f, &mut feed[i], matched);
        true
    }

    fn apply_preference_filter(&self, f: &Filter, feed: &mut [ExaminedItem], i: usize) -> bool {
        let mask = SiblingMask::of(f);
        let candidates: Vec<usize> = match self.siblings.as_ref().and_then(|s| s.get(&mask)) {
            Some(index) => index.candidates(mask, &feed[i]),
            None => (0..feed.len()).collect(),
        };
        let mut applied = false;
        for j in candidates {
            if feed[j].state.is_discarded()
                || feed[j].item.same_item(&feed[i].item)
                || !same_release(mask, &feed[i], &feed[j])
            {
                continue;
            }
            applied |= self.apply_filter(f, feed, j, false);
        }
        applied
    }
}

/// One pass over the feed (`FeedFilterManager::Filter`): pass 1 = discard/select filters,
/// pass 2 (`preferences`) = prefer filters.
pub fn run_filters(
    feed: &mut [ExaminedItem],
    filters: &[Filter],
    preferences: bool,
    ctx: &EvalCtx<'_>,
    trace: bool,
) {
    let siblings = preferences.then(|| {
        let mut m = HashMap::new();
        for f in filters.iter().filter(|f| f.action == FilterAction::Prefer) {
            let mask = SiblingMask::of(f);
            m.entry(mask)
                .or_insert_with(|| SiblingIndex::build(mask, feed));
        }
        m
    });
    let run = Run {
        ctx,
        trace,
        siblings,
    };
    run_pass(feed, filters, preferences, &run);
}

fn run_pass(feed: &mut [ExaminedItem], filters: &[Filter], preferences: bool, run: &Run<'_, '_>) {
    for i in 0..feed.len() {
        for f in filters {
            if preferences != (f.action == FilterAction::Prefer) {
                continue;
            }
            run.apply_filter(f, feed, i, true);
        }
    }
}

// ---- presets (8.10) ---------------------------------------------------------------------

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
            "(Custom)",
            "Lets you create a custom filter from scratch",
            A::Discard,
            M::All,
            O::Default,
            false,
            vec![],
        ),
        preset(
            "[Show] Anime",
            "Lets you choose the release group of an anime (Torrent preferences do the same)",
            A::Prefer,
            M::All,
            O::Default,
            false,
            vec![c(E::EpisodeGroup, Op::Equals, "SubsPlease (change this)")],
        ),
        preset(
            "Discard bad video keywords",
            "Discards everything that is AVI, DIVX, LQ, RMVB, SD, WMV or XVID",
            A::Discard,
            M::Any,
            O::Default,
            false,
            bad,
        ),
        preset(
            "Prefer new versions",
            "Prefers v2 files and above when there are earlier releases of the same episode as well",
            A::Prefer,
            M::Any,
            O::Default,
            false,
            vec![c(E::EpisodeVersion, Op::IsGreaterThan, "1")],
        ),
        preset(
            "Select currently watching",
            "Selects files that belong to anime that you're currently watching",
            A::Select,
            M::Any,
            O::Default,
            true,
            vec![c(E::UserStatus, Op::Equals, "1")],
        ),
        preset(
            "Select airing anime in plan to watch",
            "Selects files that belong to an airing anime that you're planning to watch",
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
            "Discard dropped",
            "Discards files that belong to anime that you've dropped watching",
            A::Discard,
            M::All,
            O::Default,
            true,
            vec![c(E::UserStatus, Op::Equals, "4")],
        ),
        preset(
            "Discard and deactivate not-in-list anime",
            "Discards files that do not belong to any anime in your list",
            A::Discard,
            M::Any,
            O::Deactivate,
            true,
            vec![c(E::UserStatus, Op::Equals, "0")],
        ),
        preset(
            "Discard watched and available episodes",
            "Discards episodes you've already watched or downloaded",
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
                "Picks the highest resolution when there are several releases of the same episode",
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
                "Picks the release with the most seeders when the filters above leave a tie",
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

/// The six default filters in install order (presets 5-10).
pub fn default_filters() -> Vec<Filter> {
    presets()
        .into_iter()
        .filter(|p| p.is_default)
        .map(|p| p.filter)
        .collect()
}

// ---- helper APIs (8.10) -----------------------------------------------------------------

/// `GetFansubFilter`: group names configured for this anime, in filter order.
pub fn fansub_groups(filters: &[Filter], id: MediaId) -> Vec<String> {
    filters
        .iter()
        .filter(|f| f.anime_ids.contains(&id))
        .flat_map(|f| f.conditions.iter())
        .filter(|c| c.element == Element::EpisodeGroup)
        .map(|c| c.value.clone())
        .collect()
}

/// UI text: `"A" or "B"`, `None` when empty.
pub fn fansub_preference_text(groups: &[String]) -> String {
    if groups.is_empty() {
        "None".into()
    } else {
        groups
            .iter()
            .map(|g| format!("\"{g}\""))
            .collect::<Vec<_>>()
            .join(" or ")
    }
}

/// `SetFansubFilter`. Returns whether anything changed.
pub fn set_fansub_filter(
    filters: &mut Vec<Filter>,
    id: MediaId,
    group: &str,
    resolution: &str,
    lookup: &dyn AnimeLookup,
) -> bool {
    let mut idx = 0;
    while idx < filters.len() {
        let f = &mut filters[idx];
        if !f.anime_ids.contains(&id) {
            idx += 1;
            continue;
        }
        let Some(gi) = f
            .conditions
            .iter()
            .position(|c| c.element == Element::EpisodeGroup)
        else {
            idx += 1;
            continue;
        };
        if f.anime_ids.len() > 1 {
            f.anime_ids.retain(|a| *a != id);
            if group.is_empty() {
                return true;
            }
            break;
        }
        if group.is_empty() {
            filters.remove(idx);
        } else {
            f.conditions[gi].value = group.to_string();
            if !resolution.is_empty() {
                match f
                    .conditions
                    .iter_mut()
                    .find(|c| c.element == Element::EpisodeVideoResolution)
                {
                    Some(rc) => rc.value = resolution.to_string(),
                    None => f.conditions.push(Condition::new(
                        Element::EpisodeVideoResolution,
                        Operator::Equals,
                        resolution,
                    )),
                }
            }
        }
        return true;
    }
    if group.is_empty() {
        return false;
    }
    let Some(anime) = lookup.anime(id) else {
        return false;
    };
    let mut conditions = vec![Condition::new(
        Element::EpisodeGroup,
        Operator::Equals,
        group,
    )];
    if !resolution.is_empty() {
        conditions.push(Condition::new(
            Element::EpisodeVideoResolution,
            Operator::Equals,
            resolution,
        ));
    }
    filters.push(Filter {
        name: format!("[Fansub] {}", anime.preferred_title),
        action: FilterAction::Prefer,
        anime_ids: vec![id],
        conditions,
        ..Filter::default()
    });
    true
}

/// `AddDiscardFilter` (D-16: no duplicate).
pub fn add_discard_filter(
    filters: &mut Vec<Filter>,
    id: MediaId,
    lookup: &dyn AnimeLookup,
) -> bool {
    let Some(anime) = lookup.anime(id) else {
        return false;
    };
    let f = Filter {
        name: format!("Discard \"{}\"", anime.preferred_title),
        conditions: vec![Condition::new(
            Element::MetaId,
            Operator::Equals,
            id.0.to_string(),
        )],
        ..Filter::default()
    };
    let exists = filters.iter().any(|g| {
        g.action == f.action
            && g.match_mode == f.match_mode
            && g.option == f.option
            && g.anime_ids.is_empty()
            && g.conditions == f.conditions
    });
    if exists {
        return false;
    }
    filters.push(f);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ParsedRelease, SnapshotLookup, TorrentItem};

    /// Deterministic xorshift so the generated feeds are stable across runs.
    struct Rng(u64);
    impl Rng {
        fn pick<T: Clone>(&mut self, v: &[T]) -> T {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            v[(self.0 % v.len() as u64) as usize].clone()
        }
    }

    fn random_feed(rng: &mut Rng, n: usize) -> Vec<ExaminedItem> {
        (0..n)
            .map(|k| {
                // Some titles repeat to produce `same_item` duplicates (21.1).
                let title = format!("item {}", rng.pick(&[k, k, k, 0, 1]));
                let media_id = rng
                    .pick(&[None, Some(0), Some(1), Some(2), Some(3)])
                    .map(MediaId);
                let parsed = ParsedRelease {
                    title: rng.pick(&["Show A", "show a", "Show B", ""]).into(),
                    release_group: rng
                        .pick(&["SubsPlease", "subsplease", "Erai-raws", ""])
                        .into(),
                    video_resolution: rng.pick(&["1080p", "720p", "480p", ""]).into(),
                    episode_numbers: rng.pick(&[vec![], vec![1], vec![2], vec![1, 12]]),
                    release_version: rng.pick(&[1, 1, 2]),
                    ..Default::default()
                };
                ExaminedItem {
                    item: TorrentItem {
                        key: format!("k{k}"),
                        title: title.clone(),
                        link: if rng.pick(&[true, false]) {
                            format!("https://x/{title}")
                        } else {
                            String::new()
                        },
                        ..Default::default()
                    },
                    parsed,
                    media_id,
                    episode: None,
                    category: crate::model::TorrentCategory::Anime,
                    new_episode: false,
                    state: ItemState::Blank,
                    trace: Vec::new(),
                    decision: None,
                }
            })
            .collect()
    }

    fn prefer(conditions: Vec<Condition>, mode: MatchMode, scope: Vec<MediaId>) -> Filter {
        Filter {
            name: "prefer".into(),
            action: FilterAction::Prefer,
            match_mode: mode,
            anime_ids: scope,
            conditions,
            ..Filter::default()
        }
    }

    /// Every combination of constrained identity elements, plus a scoped (strong) prefer and
    /// a discard filter so pass 2 starts from a partly discarded feed.
    fn filter_sets() -> Vec<Vec<Filter>> {
        let res = || Condition::new(Element::EpisodeVideoResolution, Operator::Equals, "1080p");
        let ident = [
            Condition::new(Element::MetaId, Operator::Equals, "1"),
            Condition::new(Element::EpisodeTitle, Operator::Contains, "show"),
            Condition::new(Element::EpisodeNumber, Operator::Equals, "1"),
            Condition::new(Element::EpisodeGroup, Operator::Equals, "SubsPlease"),
        ];
        let mut sets = Vec::new();
        for bits in 0..16usize {
            let mut cs = vec![res()];
            cs.extend(
                (0..4)
                    .filter(|b| bits & (1 << b) != 0)
                    .map(|b| ident[b].clone()),
            );
            for mode in [MatchMode::All, MatchMode::Any] {
                sets.push(vec![
                    Filter {
                        conditions: vec![Condition::new(
                            Element::EpisodeVideoResolution,
                            Operator::Equals,
                            "480p",
                        )],
                        option: DiscardOption::Deactivate,
                        ..Filter::default()
                    },
                    prefer(cs.clone(), mode, vec![]),
                    prefer(
                        vec![Condition::new(
                            Element::EpisodeVersion,
                            Operator::IsGreaterThan,
                            "1",
                        )],
                        MatchMode::All,
                        vec![],
                    ),
                    prefer(cs.clone(), mode, vec![MediaId(2)]),
                ]);
            }
        }
        sets
    }

    /// Both passes with the plain O(n^2) sibling scan (the reference behaviour).
    fn run_linear(feed: &mut [ExaminedItem], filters: &[Filter], ctx: &EvalCtx<'_>) {
        for preferences in [false, true] {
            let run = Run {
                ctx,
                trace: true,
                siblings: None,
            };
            run_pass(feed, filters, preferences, &run);
        }
    }

    #[test]
    fn bucketed_prefer_scan_matches_linear_scan() {
        let lookup = SnapshotLookup::default();
        let ctx = EvalCtx {
            lookup: &lookup,
            user: "",
        };
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut discarded = 0;
        for filters in filter_sets() {
            for n in [0, 1, 2, 5, 20, 80] {
                let feed = random_feed(&mut rng, n);
                let mut a = feed.clone();
                let mut b = feed;
                run_filters(&mut a, &filters, false, &ctx, true);
                run_filters(&mut a, &filters, true, &ctx, true);
                run_linear(&mut b, &filters, &ctx);
                assert_eq!(a, b, "filters {filters:?}");
                discarded += a.iter().filter(|i| i.state.is_discarded()).count();
            }
        }
        // The generated feeds really exercise the prefer scan.
        assert!(discarded > 1000, "{discarded}");
    }

    #[test]
    fn bucket_keys_never_split_siblings() {
        let mut rng = Rng(42);
        let feed = random_feed(&mut rng, 120);
        for bits in 0..16u32 {
            let mask = SiblingMask {
                meta_id: bits & 1 != 0,
                title: bits & 2 != 0,
                number: bits & 4 != 0,
                group: bits & 8 != 0,
            };
            for a in &feed {
                for b in &feed {
                    if same_release(mask, a, b) {
                        assert_eq!(
                            SiblingIndex::key(mask, a),
                            SiblingIndex::key(mask, b),
                            "{mask:?}"
                        );
                    }
                }
            }
        }
    }

    /// #194: one value per enabled Rank filter in list order; scope, conditions and unknown
    /// numbers give `None`, Lower negates.
    #[test]
    fn rank_values_follow_scope_order_and_fields() {
        let lookup = SnapshotLookup::default();
        let ctx = EvalCtx {
            lookup: &lookup,
            user: "",
        };
        let it =
            |media: u32, res: &str, version: u32, seeders: Option<u32>, size: u64| ExaminedItem {
                item: TorrentItem {
                    seeders,
                    size,
                    ..Default::default()
                },
                parsed: ParsedRelease {
                    video_resolution: res.into(),
                    release_version: version,
                    release_group: "Gecko".into(),
                    ..Default::default()
                },
                media_id: Some(MediaId(media)),
                episode: None,
                category: crate::model::TorrentCategory::Anime,
                new_episode: false,
                state: ItemState::Selected,
                trace: Vec::new(),
                decision: None,
            };
        let rank = |element, order| Filter {
            action: FilterAction::Rank,
            rank: RankBy { element, order },
            ..Filter::default()
        };
        let mut scoped = rank(Element::EpisodeVideoResolution, RankOrder::Higher);
        scoped.anime_ids = vec![MediaId(1)];
        let mut gecko = rank(Element::FileSize, RankOrder::Lower);
        gecko.conditions = vec![Condition::new(
            Element::EpisodeGroup,
            Operator::Equals,
            "Gecko",
        )];
        let mut off = rank(Element::Seeders, RankOrder::Higher);
        off.enabled = false;
        let filters = vec![
            scoped,
            rank(Element::EpisodeVersion, RankOrder::Higher),
            rank(Element::Seeders, RankOrder::Lower),
            off,
            gecko,
            // Other actions take no place in the list.
            Filter::default(),
        ];
        assert_eq!(
            rank_values(&filters, &it(1, "1080P", 2, Some(9), 500), &ctx),
            [Some(1080), Some(2), Some(-9), Some(-500)]
        );
        // Out of scope; unknown seeders and size.
        assert_eq!(
            rank_values(&filters, &it(2, "1080p", 1, None, 0), &ctx),
            [None, Some(1), None, None]
        );
        // None ranks below any value, also a negated one.
        assert!(Some(-9) > None);
    }
}
