//! Taiga's feed filter engine (section 8): elements, operators, actions, the two filter passes,
//! weak/strong preferences, presets and the fansub/discard helpers.

use crate::format::{FieldMap, replace, translate_number};
use crate::model::{AnimeLookup, AnimeView, ExaminedItem, FilterTrace, ItemState, MediaId};
use crate::util::{atoi, cmp_ignore_case_n, find_ci, parse_size, resolution_height};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterAction {
    #[default]
    Discard,
    Select,
    Prefer,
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
    Discard => "discard", "Discard matched items";
    Select => "select", "Select matched items";
    Prefer => "prefer", "Prefer matched items to similar ones";
});
codes!(MatchMode { All => "all", "All conditions"; Any => "any", "Any condition" });
codes!(DiscardOption {
    Default => "default", "Default";
    Deactivate => "deactivate", "Deactivate discarded items";
    Hide => "hide", "Hide discarded items";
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
            FileSize | MetaId | EpisodeNumber | MetaDateStart | MetaDateEnd | MetaEpisodes => &[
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
            | FileDescription | FileLink => &[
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
        }
    }
}

impl Filter {
    /// Select filters always use the Default option (`ChangeAction`).
    pub fn normalized(mut self) -> Self {
        if self.action == FilterAction::Select {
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
                return apply_op(c.op, resolution_height(&element), resolution_height(&value));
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

/// Trace note for a filter decision: first matching (Any) or first failing (All) condition.
fn trace_note(f: &Filter, item: &ExaminedItem, ctx: &EvalCtx<'_>) -> String {
    let c = match f.match_mode {
        MatchMode::Any => f.conditions.iter().find(|c| evaluate(c, item, ctx)),
        MatchMode::All => f.conditions.iter().find(|c| !evaluate(c, item, ctx)),
    };
    c.map(|c| condition_text(c, ctx.lookup)).unwrap_or_default()
}

struct Run<'a, 'b> {
    ctx: &'a EvalCtx<'b>,
    trace: bool,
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
        if !f.enabled || feed[i].state.is_discarded() {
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
        self.record(f, &mut feed[i], matched);
        true
    }

    fn apply_preference_filter(&self, f: &Filter, feed: &mut [ExaminedItem], i: usize) -> bool {
        let has = |e: Element| f.conditions.iter().any(|c| c.element == e);
        let (f_id, f_title, f_num, f_group) = (
            has(Element::MetaId),
            has(Element::EpisodeTitle),
            has(Element::EpisodeNumber),
            has(Element::EpisodeGroup),
        );
        let valid = |m: Option<MediaId>| m.is_some_and(|m| m.0 > 0);
        let mut applied = false;
        for j in 0..feed.len() {
            if feed[j].state.is_discarded() || feed[j].item.same_item(&feed[i].item) {
                continue;
            }
            if !valid(feed[j].media_id) && !valid(feed[i].media_id) {
                if !f_title
                    && !feed[j]
                        .parsed
                        .title
                        .eq_ignore_ascii_case(&feed[i].parsed.title)
                {
                    continue;
                }
            } else if !f_id && feed[j].media_id != feed[i].media_id {
                continue;
            }
            if !f_num && feed[j].parsed.episode_range() != feed[i].parsed.episode_range() {
                continue;
            }
            if !f_group
                && !feed[j]
                    .parsed
                    .release_group
                    .eq_ignore_ascii_case(&feed[i].parsed.release_group)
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
    let run = Run { ctx, trace };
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
            "[Fansub] Anime",
            "Lets you choose a fansub group for one or more anime",
            A::Prefer,
            M::All,
            O::Default,
            false,
            vec![c(E::EpisodeGroup, Op::Equals, "TaigaSubs (change this)")],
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
        preset(
            "Prefer high-resolution files",
            "Prefers 1080p files when there are other files of the same episode as well",
            A::Prefer,
            M::Any,
            O::Default,
            true,
            vec![c(E::EpisodeVideoResolution, Op::Equals, "1080p")],
        ),
    ]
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
