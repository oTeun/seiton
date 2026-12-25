//! One anime query model (filters, sort and group-by) shared by every collection: the list
//! (LIST-03/08/13), AniList search and browse (SRCH-01/02/04) and the season chart (SEAS-03).
//!
//! An [`AnimeQuery`] holds free text with LIST-13 field terms (`genre:action year:>=2020`),
//! the filter-bar fields and a [`Sort`]. A source says what it supports with [`Capabilities`];
//! AniList translates the query into its search variables, local collections evaluate it with
//! a pre-parsed [`QueryMatcher`]. Field terms that have a pill (`genre:`, `tag:`, `type:`,
//! `year:N`, `season:`) are lifted into the fields by [`AnimeQuery::resolved`], so typing a
//! term and picking the pill give the same result.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::anime::{Anime, AnimeUserSettings};
use crate::date::FuzzyDate;
use crate::entry::ListEntry;
use crate::enums::{AiringStatus, ListGroup, MediaFormat};
use crate::filter::{
    FieldTerm, FilterField, FilterItem, FilterOp, ListFilter, parse_season, split_op, tokenize,
    type_key,
};
use crate::format::{airing_status_name, format_name, season_name};
use crate::fuzzy::fuzzy_match;
use crate::score::ScoreFormat;
use crate::season::SeasonName;

/// AniList's fixed genre list (`GenreCollection`), for the genre filter (SRCH-04).
pub const GENRES: [&str; 19] = [
    "Action",
    "Adventure",
    "Comedy",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Hentai",
    "Horror",
    "Mahou Shoujo",
    "Mecha",
    "Music",
    "Mystery",
    "Psychological",
    "Romance",
    "Sci-Fi",
    "Slice of Life",
    "Sports",
    "Supernatural",
    "Thriller",
];

// ---- sort ---------------------------------------------------------------------------------

/// Sort keys of every collection (the list's columns, Search's sorts and the season chart's).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortKey {
    /// Free-text relevance; only offered while there is text.
    Relevance,
    #[default]
    Title,
    Progress,
    Duration,
    Rewatches,
    /// The user's score.
    Score,
    /// AniList's weighted average, the mean as fallback.
    Average,
    Popularity,
    /// Media format.
    Type,
    /// Start date.
    Season,
    Episodes,
    Started,
    Completed,
    Updated,
    Notes,
}

impl SortKey {
    pub const ALL: [SortKey; 15] = [
        SortKey::Relevance,
        SortKey::Title,
        SortKey::Progress,
        SortKey::Duration,
        SortKey::Rewatches,
        SortKey::Score,
        SortKey::Average,
        SortKey::Popularity,
        SortKey::Type,
        SortKey::Season,
        SortKey::Episodes,
        SortKey::Started,
        SortKey::Completed,
        SortKey::Updated,
        SortKey::Notes,
    ];

    /// Stable id (same as serde), persisted in the session.
    pub fn id(self) -> &'static str {
        match self {
            SortKey::Relevance => "relevance",
            SortKey::Title => "title",
            SortKey::Progress => "progress",
            SortKey::Duration => "duration",
            SortKey::Rewatches => "rewatches",
            SortKey::Score => "score",
            SortKey::Average => "average",
            SortKey::Popularity => "popularity",
            SortKey::Type => "type",
            SortKey::Season => "season",
            SortKey::Episodes => "episodes",
            SortKey::Started => "started",
            SortKey::Completed => "completed",
            SortKey::Updated => "updated",
            SortKey::Notes => "notes",
        }
    }

    pub fn from_id(s: &str) -> Option<SortKey> {
        Self::ALL.into_iter().find(|k| k.id() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Relevance => "Relevance",
            SortKey::Title => "Title",
            SortKey::Progress => "Progress",
            SortKey::Duration => "Duration",
            SortKey::Rewatches => "Rewatches",
            SortKey::Score => "My score",
            SortKey::Average => "Average score",
            SortKey::Popularity => "Popularity",
            SortKey::Type => "Format",
            SortKey::Season => "Season",
            SortKey::Episodes => "Episodes",
            SortKey::Started => "Started",
            SortKey::Completed => "Completed",
            SortKey::Updated => "Last updated",
            SortKey::Notes => "Notes",
        }
    }

    /// Taiga's per-column default direction: text and seasons ascending, numbers and dates
    /// descending (newest first).
    pub fn default_ascending(self) -> bool {
        matches!(
            self,
            SortKey::Relevance | SortKey::Title | SortKey::Type | SortKey::Notes | SortKey::Season
        )
    }
}

/// A sort key with its direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Sort {
    pub key: SortKey,
    pub ascending: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Sort::new(SortKey::Title, true)
    }
}

impl Sort {
    pub const fn new(key: SortKey, ascending: bool) -> Self {
        Self { key, ascending }
    }

    /// `key` in its default direction.
    pub fn by(key: SortKey) -> Self {
        Self::new(key, key.default_ascending())
    }
}

// ---- list scope ---------------------------------------------------------------------------

/// Membership in the user's list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListScope {
    InList,
    NotInList,
    Status(ListGroup),
}

impl ListScope {
    /// `group` is the anime's list group, `None` when it is not in the list.
    pub fn matches(self, group: Option<ListGroup>) -> bool {
        match self {
            ListScope::InList => group.is_some(),
            ListScope::NotInList => group.is_none(),
            ListScope::Status(g) => group == Some(g),
        }
    }

    pub fn label(self) -> String {
        match self {
            ListScope::InList => "In list".into(),
            ListScope::NotInList => "Not in list".into(),
            ListScope::Status(g) => g.name().into(),
        }
    }
}

// ---- query --------------------------------------------------------------------------------

/// Filters and sort of a collection. Persisted in the session (every field has a default).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimeQuery {
    /// Free text plus LIST-13 field terms (`genre:action year:>=2020`).
    pub text: String,
    pub list: Option<ListScope>,
    pub format: Option<MediaFormat>,
    pub status: Option<AiringStatus>,
    pub year: Option<u16>,
    pub season: Option<SeasonName>,
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    /// Minimum AniList average score, 1-100 inclusive.
    pub min_score: Option<u8>,
    /// Only anime whose next episode is on disk (local only).
    pub on_disk: bool,
    /// Include adult titles (AniList only).
    pub adult: bool,
    pub sort: Sort,
}

/// The filterable parts of a query, for capabilities and the filter bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QueryField {
    Text,
    List,
    Format,
    Status,
    /// Year and season together.
    Season,
    Genre,
    Tag,
    MinScore,
    OnDisk,
    Adult,
}

/// What a source supports; the filter bar hides the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub fields: &'static [QueryField],
    pub sorts: &'static [SortKey],
}

impl Capabilities {
    /// The local list: every field but Adult (the list shows what the user added) and every
    /// sort (Relevance only with text).
    pub const LOCAL: Capabilities = Capabilities {
        fields: &[
            QueryField::Text,
            QueryField::List,
            QueryField::Format,
            QueryField::Status,
            QueryField::Season,
            QueryField::Genre,
            QueryField::Tag,
            QueryField::MinScore,
            QueryField::OnDisk,
        ],
        sorts: &SortKey::ALL,
    };

    /// AniList search (SRCH-01/02/04). The list scope and On disk are applied to the results
    /// locally.
    pub const ANILIST: Capabilities = Capabilities {
        fields: &[
            QueryField::Text,
            QueryField::List,
            QueryField::Format,
            QueryField::Status,
            QueryField::Genre,
            QueryField::Tag,
            QueryField::MinScore,
            QueryField::OnDisk,
            QueryField::Adult,
        ],
        sorts: &[
            SortKey::Relevance,
            SortKey::Title,
            SortKey::Duration,
            SortKey::Average,
            SortKey::Popularity,
            SortKey::Type,
            SortKey::Season,
            SortKey::Episodes,
        ],
    };

    pub fn supports(&self, field: QueryField) -> bool {
        self.fields.contains(&field)
    }

    pub fn supports_sort(&self, key: SortKey) -> bool {
        self.sorts.contains(&key)
    }

    /// The sorts to offer: Relevance only when `has_text`.
    pub fn sort_options(&self, has_text: bool) -> Vec<SortKey> {
        self.sorts
            .iter()
            .copied()
            .filter(|k| has_text || *k != SortKey::Relevance)
            .collect()
    }
}

/// The list group of an entry that is in the list (a queued removal counts as not in it).
fn list_group(entry: Option<&ListEntry>) -> Option<ListGroup> {
    entry.filter(|e| !e.pending_delete).map(ListEntry::group)
}

/// "Fall" -> Fall; any case.
fn format_from_name(value: &str) -> Option<MediaFormat> {
    let want = type_key(value);
    MediaFormat::ALL
        .iter()
        .copied()
        .find(|f| type_key(format_name(Some(*f))) == want || type_key(f.as_str()) == want)
}

/// First letter uppercased ("isekai" -> "Isekai").
fn upper_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// AniList's spelling of a known genre, else the typed text with its first letter uppercased.
fn canonical_genre(value: &str) -> String {
    GENRES
        .iter()
        .find(|g| g.eq_ignore_ascii_case(value))
        .map_or_else(|| upper_first(value), |g| g.to_string())
}

fn push_unique(list: &mut Vec<String>, value: String) {
    if !list.iter().any(|v| v.eq_ignore_ascii_case(&value)) {
        list.push(value);
    }
}

/// Set `slot` to `value` unless it already holds a different value (then the term stays in
/// the text so both conditions still apply).
fn set_compatible<T: PartialEq>(slot: &mut Option<T>, value: T) -> bool {
    match slot {
        Some(v) if *v != value => false,
        _ => {
            *slot = Some(value);
            true
        }
    }
}

/// A token from [`tokenize`] written back as filter text, re-quoting values with spaces.
fn requote(token: &str) -> String {
    if !token.chars().any(char::is_whitespace) {
        return token.to_string();
    }
    if ListFilter::parse_term(token).is_some()
        && let Some((key, rest)) = token.split_once(':')
    {
        let (_, value) = split_op(rest);
        let op = &rest[..rest.len() - value.len()];
        return format!("{key}:{op}\"{value}\"");
    }
    format!("\"{token}\"")
}

impl AnimeQuery {
    /// Non-blank text (free text or field terms).
    pub fn has_text(&self) -> bool {
        !self.text.trim().is_empty()
    }

    /// How many filters besides text, list and sort are on, one per genre and tag (the
    /// compact bar's "Filters (3)").
    pub fn filter_count(&self) -> usize {
        [
            self.format.is_some(),
            self.status.is_some(),
            self.year.is_some(),
            self.season.is_some(),
            self.min_score.is_some(),
            self.on_disk,
            self.adult,
        ]
        .into_iter()
        .filter(|on| *on)
        .count()
            + self.genres.len()
            + self.tags.len()
    }

    /// Any filter besides text and sort (what "Clear all" resets).
    pub fn has_filters(&self) -> bool {
        self.list.is_some()
            || self.format.is_some()
            || self.status.is_some()
            || self.year.is_some()
            || self.season.is_some()
            || !self.genres.is_empty()
            || !self.tags.is_empty()
            || self.min_score.is_some()
            || self.on_disk
            || self.adult
    }

    /// Clears every filter. Keeps text and sort.
    pub fn clear_filters(&mut self) {
        *self = AnimeQuery {
            text: std::mem::take(&mut self.text),
            sort: self.sort,
            ..AnimeQuery::default()
        };
    }

    /// Clear one field (Season clears year and season).
    pub fn clear(&mut self, field: QueryField) {
        match field {
            QueryField::Text => self.text.clear(),
            QueryField::List => self.list = None,
            QueryField::Format => self.format = None,
            QueryField::Status => self.status = None,
            QueryField::Season => {
                self.year = None;
                self.season = None;
            }
            QueryField::Genre => self.genres.clear(),
            QueryField::Tag => self.tags.clear(),
            QueryField::MinScore => self.min_score = None,
            QueryField::OnDisk => self.on_disk = false,
            QueryField::Adult => self.adult = false,
        }
    }

    /// Drop one genre (case-insensitive).
    pub fn clear_genre(&mut self, name: &str) {
        self.genres.retain(|g| !g.eq_ignore_ascii_case(name));
    }

    /// Drop one tag (case-insensitive).
    pub fn clear_tag(&mut self, name: &str) {
        self.tags.retain(|t| !t.eq_ignore_ascii_case(name));
    }

    /// Filters a click can drop, with labels ("Season: Fall 2023", "Type: TV", "Genre: Action",
    /// ...), only for fields `caps` supports. Text is not included. Genres and tags
    /// get one entry each; drop them with [`clear_genre`](Self::clear_genre) /
    /// [`clear_tag`](Self::clear_tag).
    pub fn removable(&self, caps: &Capabilities) -> Vec<(QueryField, String)> {
        let mut out = Vec::new();
        if caps.supports(QueryField::List)
            && let Some(scope) = self.list
        {
            let label = match scope {
                ListScope::Status(g) => format!("My list: {}", g.name()),
                scope => scope.label().to_string(),
            };
            out.push((QueryField::List, label));
        }
        if caps.supports(QueryField::Season) {
            match (self.season, self.year) {
                (Some(s), Some(y)) => out.push((
                    QueryField::Season,
                    format!("Season: {} {y}", season_name(Some(s))),
                )),
                (Some(s), None) => out.push((
                    QueryField::Season,
                    format!("Season: {}", season_name(Some(s))),
                )),
                (None, Some(y)) => out.push((QueryField::Season, format!("Year: {y}"))),
                (None, None) => {}
            }
        }
        if caps.supports(QueryField::Format)
            && let Some(f) = self.format
        {
            out.push((
                QueryField::Format,
                format!("Format: {}", format_name(Some(f))),
            ));
        }
        if caps.supports(QueryField::Status)
            && let Some(s) = self.status
        {
            out.push((
                QueryField::Status,
                format!("Status: {}", airing_status_name(Some(s))),
            ));
        }
        if caps.supports(QueryField::Genre) {
            for g in &self.genres {
                out.push((QueryField::Genre, format!("Genre: {g}")));
            }
        }
        if caps.supports(QueryField::Tag) {
            for t in &self.tags {
                out.push((QueryField::Tag, format!("Tag: {t}")));
            }
        }
        if caps.supports(QueryField::MinScore)
            && let Some(m) = self.min_score
        {
            out.push((QueryField::MinScore, format!("Score: {m}%+")));
        }
        if caps.supports(QueryField::OnDisk) && self.on_disk {
            out.push((QueryField::OnDisk, "On disk".into()));
        }
        out
    }

    /// The query with the LIST-13 field terms that have a pill moved out of `text` into the
    /// fields: `genre:`, `tag:`, `type:`, `year:N` and `season:<name>` / `season:"<name> <year>"`
    /// / `season:<year>`, each without an ordering operator. Other terms (`eps:>12`,
    /// `year:>=2020`, `note:...`) and the free text stay in `text`. A term that contradicts a
    /// field already set (`type:movie` with Type: TV) stays too, so both still apply. Never fails.
    pub fn resolved(&self) -> AnimeQuery {
        let mut out = self.clone();
        let mut kept: Vec<String> = Vec::new();
        for token in tokenize(&self.text) {
            if token.is_empty() {
                continue;
            }
            if !out.lift(&token) {
                kept.push(requote(&token));
            }
        }
        out.text = kept.join(" ");
        out
    }

    /// Move one term into the fields; false when it is not a liftable term.
    fn lift(&mut self, token: &str) -> bool {
        let Some(Some(term)) = ListFilter::parse_term(token) else {
            return false;
        };
        if !matches!(term.op, FilterOp::Contains | FilterOp::Eq) {
            return false;
        }
        // The value as typed (the parsed term is lowercased).
        let raw = token
            .split_once(':')
            .map_or("", |(_, rest)| split_op(rest).1.trim());
        match term.field {
            FilterField::Genre => {
                push_unique(&mut self.genres, canonical_genre(raw));
                true
            }
            FilterField::Tag => {
                push_unique(&mut self.tags, upper_first(raw));
                true
            }
            FilterField::Type => match format_from_name(&term.value) {
                Some(f) => set_compatible(&mut self.format, f),
                None => false,
            },
            FilterField::Year => match term.number {
                Some(n) if n.fract() == 0.0 && (1.0..=u16::MAX as f64).contains(&n) => {
                    set_compatible(&mut self.year, n as u16)
                }
                _ => false,
            },
            FilterField::Season => {
                let Some(s) = parse_season(&term.value) else {
                    return false;
                };
                let name_ok = s.name.is_none_or(|n| self.season.is_none_or(|c| c == n));
                let year_ok = s.year == 0 || self.year.is_none_or(|y| y == s.year);
                if !(name_ok && year_ok) {
                    return false;
                }
                if s.name.is_some() {
                    self.season = s.name;
                }
                if s.year != 0 {
                    self.year = Some(s.year);
                }
                true
            }
            _ => false,
        }
    }

    /// The free text only (no field terms), trimmed; what AniList's `search` gets.
    pub fn free_text(&self) -> String {
        tokenize(&self.text)
            .into_iter()
            .filter(|t| !t.is_empty() && ListFilter::parse_term(t).is_none())
            .collect::<Vec<_>>()
            .join(" ")
            .trim()
            .to_string()
    }

    /// The field terms no pill holds (`score:>=8`, `eps:>12`), as typed. Search sends only the
    /// pills and the free text to AniList and names these as ignored (#112).
    pub fn field_terms(&self) -> Vec<String> {
        tokenize(&self.resolved().text)
            .into_iter()
            .filter(|t| !t.is_empty() && ListFilter::parse_term(t).is_some())
            .map(|t| requote(&t))
            .collect()
    }

    /// A pre-parsed matcher for fast local filtering (1000 entries per keystroke).
    pub fn matcher(&self) -> QueryMatcher {
        let query = self.resolved();
        let terms = ListFilter::parse(&query.text).terms;
        let text = query.free_text();
        QueryMatcher {
            text_lower: text.to_lowercase(),
            text,
            terms,
            query,
        }
    }

    /// The sort to apply: `self.sort`, except Relevance without free text, which becomes
    /// `fallback`.
    pub fn sort_in_force(&self, fallback: Sort) -> Sort {
        if self.sort.key == SortKey::Relevance && self.free_text().is_empty() {
            fallback
        } else {
            self.sort
        }
    }
}

// ---- local evaluation ---------------------------------------------------------------------

/// One anime as the local evaluator sees it.
pub struct QueryItem<'a> {
    pub anime: &'a Anime,
    pub entry: Option<&'a ListEntry>,
    pub user: Option<&'a AnimeUserSettings>,
    /// The title shown (display override or preferred language).
    pub display_title: &'a str,
    pub score_format: ScoreFormat,
    /// The next episode to watch is in the library.
    pub next_on_disk: bool,
}

impl<'a> QueryItem<'a> {
    fn filter_item(&self) -> FilterItem<'a> {
        FilterItem {
            anime: self.anime,
            entry: self.entry,
            user: self.user,
            display_title: self.display_title,
            score_format: self.score_format,
        }
    }

    /// Every name the free text is matched against (LIST-08).
    fn names(&self) -> impl Iterator<Item = &'a str> {
        std::iter::once(self.display_title).chain(self.anime.all_titles_with_user(self.user))
    }
}

/// The season year: AniList's `seasonYear`, else the start date's season (as `year:` does).
pub(crate) fn year_of(a: &Anime) -> Option<u16> {
    let y = a.season_info().year;
    let y = if y == 0 { a.start_date.year } else { y };
    (y != 0).then_some(y)
}

/// Relevance of an item that does not match the text at all.
const NO_MATCH: i32 = -1_000_000;

/// A resolved [`AnimeQuery`] ready for evaluation: parsed LIST-13 terms and the free text.
#[derive(Clone, Debug)]
pub struct QueryMatcher {
    query: AnimeQuery,
    terms: Vec<FieldTerm>,
    text: String,
    text_lower: String,
}

impl QueryMatcher {
    /// The resolved query.
    pub fn query(&self) -> &AnimeQuery {
        &self.query
    }

    /// Every filter of the query: list scope, format, airing status (`anime.status`), year,
    /// season, every genre and tag (case-insensitive), minimum average score (mean as
    /// fallback), next episode on disk, the remaining LIST-13 terms and the free text as a
    /// LIST-08 fuzzy match on every title and synonym. Adult titles are not filtered locally:
    /// the list shows what the user added.
    pub fn matches(&self, item: &QueryItem<'_>) -> bool {
        let q = &self.query;
        let a = item.anime;
        if q.list.is_some_and(|s| !s.matches(list_group(item.entry))) {
            return false;
        }
        if q.format.is_some_and(|f| a.format != Some(f))
            || q.status.is_some_and(|s| a.status != Some(s))
            || q.year.is_some_and(|y| year_of(a) != Some(y))
            || q.season.is_some_and(|s| a.season_info().name != Some(s))
        {
            return false;
        }
        if !q
            .genres
            .iter()
            .all(|want| a.genres.iter().any(|g| g.eq_ignore_ascii_case(want)))
            || !q
                .tags
                .iter()
                .all(|want| a.tags.iter().any(|t| t.name.eq_ignore_ascii_case(want)))
        {
            return false;
        }
        if let Some(min) = q.min_score.filter(|m| *m > 0)
            && a.average_score.or(a.mean_score).is_none_or(|s| s < min)
        {
            return false;
        }
        if q.on_disk && !item.next_on_disk {
            return false;
        }
        if !self.terms.is_empty() {
            let fi = item.filter_item();
            if !self.terms.iter().all(|t| t.matches(&fi)) {
                return false;
            }
        }
        self.text.is_empty()
            || item
                .names()
                .any(|name| fuzzy_match(&self.text, name).is_some())
    }

    /// Free-text relevance for [`SortKey::Relevance`]: higher is better (an exact title beats a
    /// prefix, which beats the best fuzzy score); 0 without text.
    pub fn relevance(&self, item: &QueryItem<'_>) -> i32 {
        if self.text.is_empty() {
            return 0;
        }
        let mut tier = 0;
        let mut best: Option<i32> = None;
        for name in item.names() {
            let lower = name.to_lowercase();
            if lower == self.text_lower {
                tier = tier.max(2_000_000);
            } else if lower.starts_with(&self.text_lower) {
                tier = tier.max(1_000_000);
            }
            if let Some(m) = fuzzy_match(&self.text, name) {
                best = Some(best.map_or(m.score, |b| b.max(m.score)));
            }
        }
        match best {
            Some(score) => tier + score,
            None if tier > 0 => tier,
            None => NO_MATCH,
        }
    }

    /// Compare two items under `sort`, with the shown title (ascending, case-insensitive) as
    /// the tiebreak. Unknown values (no entry, no value, empty dates, 0 episodes, unscored,
    /// empty notes) sort last in both directions. Progress sorts by ratio, then progress
    /// (LIST-03). Relevance is always highest first. Sorting a large list by relevance computes
    /// it per comparison; cache it with `sort_by_cached_key` when that matters.
    pub fn compare(&self, sort: Sort, a: &QueryItem<'_>, b: &QueryItem<'_>) -> Ordering {
        let asc = sort.ascending;
        fn entry<'a>(i: &QueryItem<'a>) -> Option<&'a ListEntry> {
            i.entry
        }
        let primary = match sort.key {
            SortKey::Relevance => self.relevance(b).cmp(&self.relevance(a)),
            SortKey::Title => directed(title_cmp(a, b), asc),
            SortKey::Progress => {
                let key = |i: &QueryItem<'_>| {
                    entry(i).map(|e| {
                        let ratio =
                            crate::anime::progress_ratio(e.progress, i.anime.total_episodes());
                        (ratio, e.progress)
                    })
                };
                unknown_last(key(a), key(b), asc, |x, y| {
                    x.0.total_cmp(&y.0).then(x.1.cmp(&y.1))
                })
            }
            SortKey::Duration => {
                let key = |i: &QueryItem<'_>| i.anime.duration.filter(|d| *d > 0);
                unknown_last(key(a), key(b), asc, Ord::cmp)
            }
            SortKey::Rewatches => {
                let key = |i: &QueryItem<'_>| entry(i).map(|e| e.repeat);
                unknown_last(key(a), key(b), asc, Ord::cmp)
            }
            SortKey::Score => {
                let key = |i: &QueryItem<'_>| entry(i).map(|e| e.score).filter(|s| *s > 0);
                unknown_last(key(a), key(b), asc, Ord::cmp)
            }
            SortKey::Average => {
                let key = |i: &QueryItem<'_>| {
                    i.anime
                        .average_score
                        .or(i.anime.mean_score)
                        .filter(|s| *s > 0)
                };
                unknown_last(key(a), key(b), asc, Ord::cmp)
            }
            SortKey::Popularity => {
                let key = |i: &QueryItem<'_>| i.anime.popularity;
                unknown_last(key(a), key(b), asc, Ord::cmp)
            }
            SortKey::Type => {
                let key = |i: &QueryItem<'_>| i.anime.format.map(|f| format_name(Some(f)));
                unknown_last(key(a), key(b), asc, Ord::cmp)
            }
            SortKey::Season => {
                let key = |i: &QueryItem<'_>| known_date(i.anime.start_date);
                unknown_last(key(a), key(b), asc, Ord::cmp)
            }
            SortKey::Episodes => {
                let key = |i: &QueryItem<'_>| i.anime.total_episodes();
                unknown_last(key(a), key(b), asc, Ord::cmp)
            }
            SortKey::Started => {
                let key = |i: &QueryItem<'_>| entry(i).and_then(|e| known_date(e.started_at));
                unknown_last(key(a), key(b), asc, Ord::cmp)
            }
            SortKey::Completed => {
                let key = |i: &QueryItem<'_>| entry(i).and_then(|e| known_date(e.completed_at));
                unknown_last(key(a), key(b), asc, Ord::cmp)
            }
            SortKey::Updated => {
                let key = |i: &QueryItem<'_>| entry(i).map(|e| e.updated_at).filter(|t| *t > 0);
                unknown_last(key(a), key(b), asc, Ord::cmp)
            }
            SortKey::Notes => {
                fn notes<'a>(i: &QueryItem<'a>) -> Option<&'a str> {
                    i.entry.map(|e| e.notes.trim()).filter(|n| !n.is_empty())
                }
                unknown_last(notes(a), notes(b), asc, |x, y| caseless_cmp(x, y))
            }
        };
        primary
            .then_with(|| title_cmp(a, b))
            .then_with(|| a.anime.id.cmp(&b.anime.id))
    }
}

fn directed(ord: Ordering, ascending: bool) -> Ordering {
    if ascending { ord } else { ord.reverse() }
}

/// `None` sorts last whatever the direction.
fn unknown_last<T>(
    x: Option<T>,
    y: Option<T>,
    ascending: bool,
    cmp: impl Fn(&T, &T) -> Ordering,
) -> Ordering {
    match (x, y) {
        (Some(x), Some(y)) => directed(cmp(&x, &y), ascending),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn known_date(d: FuzzyDate) -> Option<FuzzyDate> {
    (!d.is_empty()).then_some(d)
}

/// Case-insensitive comparison without allocating.
fn caseless_cmp(a: &str, b: &str) -> Ordering {
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
}

fn title_cmp(a: &QueryItem<'_>, b: &QueryItem<'_>) -> Ordering {
    caseless_cmp(a.display_title, b.display_title)
}

// ---- group-by (SEAS-03) -------------------------------------------------------------------

/// Group-by of a collection (SEAS-03), available to every collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupBy {
    AiringStatus,
    ListStatus,
    Type,
}

impl GroupBy {
    pub const ALL: [GroupBy; 3] = [GroupBy::AiringStatus, GroupBy::ListStatus, GroupBy::Type];

    pub fn id(self) -> &'static str {
        match self {
            GroupBy::AiringStatus => "airing_status",
            GroupBy::ListStatus => "list_status",
            GroupBy::Type => "type",
        }
    }

    pub fn from_id(s: &str) -> Option<GroupBy> {
        Self::ALL.into_iter().find(|g| g.id() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            GroupBy::AiringStatus => "Airing status",
            GroupBy::ListStatus => "My list",
            GroupBy::Type => "Format",
        }
    }
}

const AIRING_ORDER: [AiringStatus; 5] = [
    AiringStatus::Releasing,
    AiringStatus::Finished,
    AiringStatus::NotYetReleased,
    AiringStatus::Hiatus,
    AiringStatus::Cancelled,
];
const FORMAT_ORDER: [MediaFormat; 7] = [
    MediaFormat::Tv,
    MediaFormat::TvShort,
    MediaFormat::Movie,
    MediaFormat::Special,
    MediaFormat::Ova,
    MediaFormat::Ona,
    MediaFormat::Music,
];

/// Group order and label of an anime.
fn group_of(
    anime: &Anime,
    list: Option<ListGroup>,
    by: GroupBy,
    today_jst: &FuzzyDate,
) -> (usize, &'static str) {
    match by {
        GroupBy::AiringStatus => {
            let s = anime.airing_status(today_jst);
            let i = AIRING_ORDER.iter().position(|x| *x == s).unwrap_or(0);
            (i, airing_status_name(Some(s)))
        }
        GroupBy::ListStatus => match list {
            Some(g) => (g as usize, g.name()),
            None => (ListGroup::ALL.len(), "Not in list"),
        },
        GroupBy::Type => match anime.format {
            Some(f) => (
                FORMAT_ORDER
                    .iter()
                    .position(|x| *x == f)
                    .unwrap_or(FORMAT_ORDER.len()),
                format_name(Some(f)),
            ),
            None => (FORMAT_ORDER.len(), format_name(None)),
        },
    }
}

/// Split `items` into labelled groups in a fixed order; empty groups are left out. Items keep
/// their order inside a group. `key` gives an item's anime and list group.
pub fn group_items<T>(
    items: Vec<T>,
    by: GroupBy,
    today_jst: &FuzzyDate,
    key: impl Fn(&T) -> (&Anime, Option<ListGroup>),
) -> Vec<(&'static str, Vec<T>)> {
    let mut groups: Vec<(usize, &'static str, Vec<T>)> = Vec::new();
    for item in items {
        let (order, label) = {
            let (anime, list) = key(&item);
            group_of(anime, list, by, today_jst)
        };
        match groups.iter_mut().find(|g| g.0 == order) {
            Some(g) => g.2.push(item),
            None => groups.push((order, label, vec![item])),
        }
    }
    groups.sort_by_key(|g| g.0);
    groups.into_iter().map(|(_, l, v)| (l, v)).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn filter_count_counts_each_genre() {
        let mut q = AnimeQuery::default();
        assert_eq!(q.filter_count(), 0);
        q.genres = vec!["Action".into(), "Drama".into()];
        q.on_disk = true;
        assert_eq!(q.filter_count(), 3);
        assert_eq!(q.has_filters(), q.filter_count() > 0);
    }

    use super::*;
    use crate::anime::Tag;
    use crate::enums::ListStatus;
    use crate::ids::AnimeId;

    // ---- fixtures ----

    fn aot() -> Anime {
        let mut a = Anime::new(AnimeId(16498));
        a.titles.romaji = "Shingeki no Kyojin".into();
        a.titles.english = "Attack on Titan".into();
        a.titles.native = "進撃の巨人".into();
        a.synonyms = vec!["AoT".into()];
        a.format = Some(MediaFormat::Tv);
        a.status = Some(AiringStatus::Finished);
        a.episodes = Some(25);
        a.duration = Some(24);
        a.season = Some(SeasonName::Spring);
        a.season_year = Some(2013);
        a.start_date = FuzzyDate::new(2013, 4, 7);
        a.genres = vec!["Action".into(), "Drama".into()];
        a.tags = vec![Tag {
            name: "Military".into(),
            is_spoiler: false,
        }];
        a.average_score = Some(85);
        a.popularity = Some(900_000);
        a
    }

    fn frieren() -> Anime {
        let mut a = Anime::new(AnimeId(154587));
        a.titles.romaji = "Sousou no Frieren".into();
        a.titles.english = "Frieren: Beyond Journey's End".into();
        a.format = Some(MediaFormat::Tv);
        a.status = Some(AiringStatus::Finished);
        a.episodes = Some(28);
        a.duration = Some(24);
        a.season = Some(SeasonName::Fall);
        a.season_year = Some(2023);
        a.start_date = FuzzyDate::new(2023, 9, 29);
        a.genres = vec!["Adventure".into(), "Fantasy".into()];
        a.tags = vec![Tag {
            name: "Elf".into(),
            is_spoiler: false,
        }];
        a.mean_score = Some(90);
        a.popularity = Some(500_000);
        a
    }

    fn entry(id: u32, status: ListStatus) -> ListEntry {
        let mut e = ListEntry::new(AnimeId(id));
        e.status = status;
        e
    }

    fn item<'a>(a: &'a Anime, e: Option<&'a ListEntry>) -> QueryItem<'a> {
        QueryItem {
            anime: a,
            entry: e,
            user: None,
            display_title: &a.titles.romaji,
            score_format: ScoreFormat::Point10,
            next_on_disk: false,
        }
    }

    #[test]
    fn field_terms_are_what_no_pill_holds() {
        // Search lifts `genre:` into a pill and sends "frieren"; `score:` and `eps:` are left.
        let query = q("frieren score:>=8 genre:action eps:>12");
        assert_eq!(query.resolved().genres, vec!["Action".to_string()]);
        assert_eq!(query.free_text(), "frieren");
        assert_eq!(query.field_terms(), vec!["score:>=8", "eps:>12"]);
        assert!(q("frieren genre:action").field_terms().is_empty());
        assert!(q("").field_terms().is_empty());
    }

    fn q(text: &str) -> AnimeQuery {
        AnimeQuery {
            text: text.into(),
            ..Default::default()
        }
    }

    // ---- model ----

    #[test]
    fn sort_keys_round_trip_and_defaults() {
        for k in SortKey::ALL {
            assert_eq!(SortKey::from_id(k.id()), Some(k));
            let json = serde_json::to_string(&k).unwrap();
            assert_eq!(json, format!("\"{}\"", k.id()));
            assert!(!k.label().is_empty());
        }
        assert_eq!(SortKey::from_id("bogus"), None);
        assert_eq!(SortKey::default(), SortKey::Title);
        assert_eq!(SortKey::Score.label(), "My score");
        assert_eq!(SortKey::Updated.label(), "Last updated");
        let asc: Vec<SortKey> = SortKey::ALL
            .into_iter()
            .filter(|k| k.default_ascending())
            .collect();
        assert_eq!(
            asc,
            [
                SortKey::Relevance,
                SortKey::Title,
                SortKey::Type,
                SortKey::Season,
                SortKey::Notes
            ]
        );
        assert_eq!(Sort::default(), Sort::new(SortKey::Title, true));
        assert_eq!(
            Sort::by(SortKey::Average),
            Sort::new(SortKey::Average, false)
        );
        assert_eq!(Sort::by(SortKey::Season), Sort::new(SortKey::Season, true));
    }

    #[test]
    fn query_serde_round_trip() {
        let query = AnimeQuery {
            text: "frieren eps:>12".into(),
            list: Some(ListScope::Status(ListGroup::Watching)),
            format: Some(MediaFormat::Tv),
            status: Some(AiringStatus::Releasing),
            year: Some(2023),
            season: Some(SeasonName::Fall),
            genres: vec!["Fantasy".into()],
            tags: vec!["Elf".into()],
            min_score: Some(80),
            on_disk: true,
            adult: true,
            sort: Sort::new(SortKey::Popularity, false),
        };
        let json = serde_json::to_string(&query).unwrap();
        let back: AnimeQuery = serde_json::from_str(&json).unwrap();
        assert_eq!(back, query);
        for scope in [ListScope::InList, ListScope::NotInList] {
            let json = serde_json::to_string(&scope).unwrap();
            assert_eq!(serde_json::from_str::<ListScope>(&json).unwrap(), scope);
        }
        // Missing fields take their defaults.
        let empty: AnimeQuery = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, AnimeQuery::default());
        let partial: AnimeQuery = serde_json::from_str(r#"{"sort":{"key":"season"}}"#).unwrap();
        assert_eq!(partial.sort, Sort::new(SortKey::Season, true));
        assert_eq!(
            serde_json::from_str::<AnimeQuery>(r#"{"list":"not_in_list"}"#)
                .unwrap()
                .list,
            Some(ListScope::NotInList)
        );
    }

    #[test]
    fn list_scope_matches_and_labels() {
        use ListGroup::*;
        assert!(ListScope::InList.matches(Some(Paused)));
        assert!(!ListScope::InList.matches(None));
        assert!(ListScope::NotInList.matches(None));
        assert!(!ListScope::NotInList.matches(Some(Paused)));
        assert!(ListScope::Status(Watching).matches(Some(Watching)));
        assert!(!ListScope::Status(Watching).matches(Some(Planning)));
        assert_eq!(ListScope::InList.label(), "In list");
        assert_eq!(ListScope::NotInList.label(), "Not in list");
        assert_eq!(ListScope::Status(Planning).label(), "Planning");
    }

    #[test]
    fn capabilities() {
        let local = Capabilities::LOCAL;
        let anilist = Capabilities::ANILIST;
        assert!(local.supports(QueryField::OnDisk));
        assert!(!local.supports(QueryField::Adult));
        assert!(anilist.supports(QueryField::Adult));
        assert!(!anilist.supports(QueryField::Season));
        assert!(anilist.supports(QueryField::List));
        for k in SortKey::ALL {
            assert!(local.supports_sort(k), "{k:?}");
        }
        assert!(!anilist.supports_sort(SortKey::Progress));
        assert!(anilist.supports_sort(SortKey::Episodes));
        assert!(!local.sort_options(false).contains(&SortKey::Relevance));
        assert_eq!(local.sort_options(true).len(), 15);
        assert_eq!(local.sort_options(false).len(), 14);
        assert_eq!(
            anilist.sort_options(true)[..2],
            [SortKey::Relevance, SortKey::Title]
        );
        assert_eq!(anilist.sort_options(false).len(), 7);
    }

    #[test]
    fn filters_clear_and_removable() {
        let mut query = AnimeQuery {
            text: "x".into(),
            sort: Sort::by(SortKey::Popularity),
            ..Default::default()
        };
        assert!(query.has_text());
        assert!(!query.has_filters());
        assert!(!q("   ").has_text());
        query.list = Some(ListScope::InList);
        query.year = Some(2023);
        query.season = Some(SeasonName::Fall);
        query.format = Some(MediaFormat::Tv);
        query.status = Some(AiringStatus::Releasing);
        query.genres = vec!["Action".into(), "Drama".into()];
        query.tags = vec!["Elf".into()];
        query.min_score = Some(80);
        query.on_disk = true;
        query.adult = true;
        assert!(query.has_filters());

        let labels = |q: &AnimeQuery, caps: &Capabilities| -> Vec<String> {
            q.removable(caps).into_iter().map(|(_, l)| l).collect()
        };
        assert_eq!(
            labels(&query, &Capabilities::LOCAL),
            [
                "In list",
                "Season: Fall 2023",
                "Format: TV",
                "Status: Airing",
                "Genre: Action",
                "Genre: Drama",
                "Tag: Elf",
                "Score: 80%+",
                "On disk"
            ]
        );
        // On Browse the season is not a filter.
        assert!(!labels(&query, &Capabilities::ANILIST).contains(&"Season: Fall 2023".into()));

        let mut q2 = query.clone();
        q2.year = None;
        assert_eq!(labels(&q2, &Capabilities::LOCAL)[1], "Season: Fall");
        q2.year = Some(2023);
        q2.season = None;
        assert_eq!(labels(&q2, &Capabilities::LOCAL)[1], "Year: 2023");

        q2.clear_genre("action");
        assert_eq!(q2.genres, ["Drama"]);
        q2.clear_tag("ELF");
        assert!(q2.tags.is_empty());

        let mut q3 = query.clone();
        q3.clear(QueryField::Season);
        assert_eq!((q3.year, q3.season), (None, None));
        q3.clear(QueryField::Genre);
        assert!(q3.genres.is_empty());
        q3.clear(QueryField::Text);
        assert!(q3.text.is_empty());
        q3.clear(QueryField::List);
        assert!(q3.list.is_none());
        for f in [
            QueryField::Format,
            QueryField::Status,
            QueryField::Tag,
            QueryField::MinScore,
            QueryField::OnDisk,
            QueryField::Adult,
        ] {
            q3.clear(f);
        }
        assert!(!q3.has_filters());

        query.clear_filters();
        assert!(!query.has_filters());
        assert_eq!(query.text, "x");
        assert_eq!(query.list, None);
        assert_eq!(query.sort, Sort::by(SortKey::Popularity));
    }

    // ---- resolved ----

    #[test]
    fn resolved_lifts_pill_terms() {
        let r = q("genre:action frieren tag:elf type:tv year:2020 eps:>12").resolved();
        assert_eq!(r.genres, ["Action"]);
        assert_eq!(r.tags, ["Elf"]);
        assert_eq!(r.format, Some(MediaFormat::Tv));
        assert_eq!(r.year, Some(2020));
        assert_eq!(r.text, "frieren eps:>12");
        assert_eq!(r.free_text(), "frieren");

        // Canonical genre spelling; unknown genres keep the text with a capital.
        let r = q(r#"genre:"slice of life" genre:SCI-FI genre:isekai genre:action"#).resolved();
        assert_eq!(r.genres, ["Slice of Life", "Sci-Fi", "Isekai", "Action"]);
        // No duplicates with the pills.
        let mut query = q("genre:action");
        query.genres = vec!["Action".into()];
        assert_eq!(query.resolved().genres, ["Action"]);

        // Seasons.
        let r = q(r#"season:"spring 2020""#).resolved();
        assert_eq!((r.season, r.year), (Some(SeasonName::Spring), Some(2020)));
        assert!(r.text.is_empty());
        let r = q("season:fall").resolved();
        assert_eq!((r.season, r.year), (Some(SeasonName::Fall), None));
        let r = q("season:2019").resolved();
        assert_eq!((r.season, r.year), (None, Some(2019)));
        let r = q("season:=winter").resolved();
        assert_eq!(r.season, Some(SeasonName::Winter));

        // Type spellings.
        assert_eq!(
            q("type:tv_short").resolved().format,
            Some(MediaFormat::TvShort)
        );
        assert_eq!(
            q(r#"type:"TV Short""#).resolved().format,
            Some(MediaFormat::TvShort)
        );
        assert_eq!(q("type:Movie").resolved().format, Some(MediaFormat::Movie));
    }

    #[test]
    fn resolved_keeps_other_terms() {
        for text in [
            "year:>=2020",
            "eps:>12",
            "score:>=8",
            r#"season:>="spring 2020""#,
            "type:bogus",
            "season:bogus",
            "genre:>x",
            "eps:",
            "re:zero",
            r#"note:"with friends""#,
            r#""attack on""#,
        ] {
            let r = q(text).resolved();
            assert_eq!(r.text, text, "{text}");
            assert!(!r.has_filters(), "{text}");
        }
        // A term contradicting a pill stays in the text.
        let mut query = q("type:movie year:2020 season:fall");
        query.format = Some(MediaFormat::Tv);
        query.year = Some(2021);
        let r = query.resolved();
        assert_eq!(r.format, Some(MediaFormat::Tv));
        assert_eq!(r.year, Some(2021));
        assert_eq!(r.season, Some(SeasonName::Fall));
        assert_eq!(r.text, "type:movie year:2020");
        // Resolving twice changes nothing.
        assert_eq!(r.resolved(), r);
        // Spacing is normalised.
        assert_eq!(q("  a   b  ").resolved().text, "a b");
    }

    #[test]
    fn free_text_and_sort_in_force() {
        assert_eq!(
            q("  Frieren  genre:fantasy eps:>12 ").free_text(),
            "Frieren"
        );
        assert_eq!(q("genre:fantasy").free_text(), "");
        assert_eq!(q("re:zero").free_text(), "re:zero");

        let fallback = Sort::by(SortKey::Average);
        let mut query = q("genre:action");
        query.sort = Sort::by(SortKey::Relevance);
        assert_eq!(query.sort_in_force(fallback), fallback);
        query.text = "frieren".into();
        assert_eq!(query.sort_in_force(fallback), Sort::by(SortKey::Relevance));
        query.sort = Sort::by(SortKey::Episodes);
        query.text.clear();
        assert_eq!(query.sort_in_force(fallback), Sort::by(SortKey::Episodes));
    }

    // ---- matcher ----

    #[test]
    fn matcher_filters_one_by_one() {
        let a = aot();
        let f = frieren();
        let watching = entry(16498, ListStatus::Repeating);
        let check = |query: AnimeQuery| -> (bool, bool) {
            let m = query.matcher();
            (
                m.matches(&item(&a, Some(&watching))),
                m.matches(&item(&f, None)),
            )
        };
        let with = |f: fn(&mut AnimeQuery)| {
            let mut query = AnimeQuery::default();
            f(&mut query);
            query
        };
        assert_eq!(check(AnimeQuery::default()), (true, true));
        assert_eq!(
            check(with(|q| q.list = Some(ListScope::InList))),
            (true, false)
        );
        assert_eq!(
            check(with(|q| q.list = Some(ListScope::NotInList))),
            (false, true)
        );
        assert_eq!(
            check(with(
                |q| q.list = Some(ListScope::Status(ListGroup::Watching))
            )),
            (true, false)
        );
        assert_eq!(
            check(with(
                |q| q.list = Some(ListScope::Status(ListGroup::Planning))
            )),
            (false, false)
        );
        assert_eq!(
            check(with(|q| q.format = Some(MediaFormat::Tv))),
            (true, true)
        );
        assert_eq!(
            check(with(|q| q.format = Some(MediaFormat::Movie))),
            (false, false)
        );
        assert_eq!(
            check(with(|q| q.status = Some(AiringStatus::Releasing))),
            (false, false)
        );
        assert_eq!(
            check(with(|q| q.status = Some(AiringStatus::Finished))),
            (true, true)
        );
        assert_eq!(check(with(|q| q.year = Some(2013))), (true, false));
        assert_eq!(
            check(with(|q| q.season = Some(SeasonName::Fall))),
            (false, true)
        );
        assert_eq!(
            check(with(|q| {
                q.season = Some(SeasonName::Fall);
                q.year = Some(2023)
            })),
            (false, true)
        );
        assert_eq!(
            check(with(|q| q.genres = vec!["action".into()])),
            (true, false)
        );
        assert_eq!(
            check(with(|q| q.genres = vec!["Action".into(), "Comedy".into()])),
            (false, false)
        );
        assert_eq!(check(with(|q| q.tags = vec!["ELF".into()])), (false, true));
        // Average score, mean as fallback (Frieren has only a mean of 90).
        assert_eq!(check(with(|q| q.min_score = Some(85))), (true, true));
        assert_eq!(check(with(|q| q.min_score = Some(86))), (false, true));
        assert_eq!(check(with(|q| q.min_score = Some(0))), (true, true));
        // Adult is not filtered locally.
        assert_eq!(check(with(|q| q.adult = false)), (true, true));

        // On disk.
        let query = with(|q| q.on_disk = true);
        let m = query.matcher();
        let mut it = item(&a, None);
        assert!(!m.matches(&it));
        it.next_on_disk = true;
        assert!(m.matches(&it));

        // A queued removal is not in the list.
        let mut removed = entry(16498, ListStatus::Current);
        removed.pending_delete = true;
        let m = with(|q| q.list = Some(ListScope::NotInList)).matcher();
        assert!(m.matches(&item(&a, Some(&removed))));

        // Unknown score or year never match a set filter.
        let bare = Anime::new(AnimeId(1));
        assert!(
            !with(|q| q.min_score = Some(1))
                .matcher()
                .matches(&item(&bare, None))
        );
        assert!(
            !with(|q| q.year = Some(2013))
                .matcher()
                .matches(&item(&bare, None))
        );
        // The year falls back to the start date.
        let mut dated = Anime::new(AnimeId(2));
        dated.start_date = FuzzyDate::new(2013, 4, 1);
        assert!(
            with(|q| q.year = Some(2013))
                .matcher()
                .matches(&item(&dated, None))
        );
    }

    #[test]
    fn free_text_is_fuzzy_over_every_name() {
        let a = aot();
        let m = |text: &str, it: &QueryItem<'_>| q(text).matcher().matches(it);
        let it = item(&a, None);
        assert!(m("", &it));
        assert!(m("snk", &it));
        assert!(m("attack titan", &it));
        assert!(m("aot", &it));
        assert!(m("進撃", &it));
        assert!(!m("naruto", &it));
        // The shown title and the user's synonyms count too.
        let user = AnimeUserSettings {
            synonyms: vec!["Wall Show".into()],
            ..Default::default()
        };
        let it = QueryItem {
            user: Some(&user),
            display_title: "Titans",
            ..item(&a, None)
        };
        assert!(m("wall show", &it));
        assert!(m("titans", &it));
    }

    #[test]
    fn typed_terms_equal_pills() {
        let a = aot();
        let f = frieren();
        let mut old = Anime::new(AnimeId(3));
        old.titles.romaji = "Old Action".into();
        old.genres = vec!["Action".into()];
        old.season_year = Some(1999);
        let mut new = aot();
        new.id = AnimeId(4);
        new.season_year = Some(2022);
        let all = [&a, &f, &old, &new];
        let hits = |query: &AnimeQuery| -> Vec<u32> {
            let m = query.matcher();
            all.iter()
                .filter(|x| m.matches(&item(x, None)))
                .map(|x| x.id.0)
                .collect()
        };
        let typed = q("genre:action year:>=2020");
        let mut pills = q("year:>=2020");
        pills.genres = vec!["Action".into()];
        assert_eq!(hits(&typed), [4]);
        assert_eq!(hits(&typed), hits(&pills));

        let typed = q(r#"season:"fall 2023" type:tv tag:elf"#);
        let pills = AnimeQuery {
            season: Some(SeasonName::Fall),
            year: Some(2023),
            format: Some(MediaFormat::Tv),
            tags: vec!["Elf".into()],
            ..Default::default()
        };
        assert_eq!(hits(&typed), [154587]);
        assert_eq!(hits(&typed), hits(&pills));

        // Remaining terms work through the matcher, with free text.
        assert_eq!(hits(&q("eps:>25")), [154587]);
        assert_eq!(hits(&q("eps:>=25 titan")), [16498, 4]);
        assert_eq!(hits(&q("year:2013 kyojin")), [16498]);
    }

    #[test]
    fn relevance_ranks_exact_then_prefix_then_fuzzy() {
        let mut exact = Anime::new(AnimeId(1));
        exact.titles.romaji = "One Piece".into();
        let mut prefix = Anime::new(AnimeId(2));
        prefix.titles.romaji = "One Piece Film: Red".into();
        let mut fuzzy = Anime::new(AnimeId(3));
        fuzzy.titles.romaji = "Ore no Imouto ga Piece".into();
        let mut none = Anime::new(AnimeId(4));
        none.titles.romaji = "Bleach".into();
        let m = q("one piece").matcher();
        let r = |a: &Anime| m.relevance(&item(a, None));
        assert!(r(&exact) > r(&prefix));
        assert!(r(&prefix) > r(&fuzzy));
        assert!(r(&fuzzy) > r(&none));
        assert_eq!(q("").matcher().relevance(&item(&exact, None)), 0);
        assert_eq!(
            q("genre:action").matcher().relevance(&item(&exact, None)),
            0
        );

        // Relevance sorts highest first in both directions.
        for asc in [true, false] {
            let sort = Sort::new(SortKey::Relevance, asc);
            assert_eq!(
                m.compare(sort, &item(&exact, None), &item(&prefix, None)),
                Ordering::Less
            );
        }
    }

    // ---- compare ----

    /// Ids of `items` sorted by `sort`.
    fn sorted(sort: Sort, items: &[(Anime, Option<ListEntry>)]) -> Vec<u32> {
        let m = AnimeQuery::default().matcher();
        let mut v: Vec<QueryItem<'_>> = items.iter().map(|(a, e)| item(a, e.as_ref())).collect();
        v.sort_by(|a, b| m.compare(sort, a, b));
        v.iter().map(|i| i.anime.id.0).collect()
    }

    #[test]
    fn compare_every_key_with_unknown_last() {
        // 1 "b": small values, 2 "a": large values, 3 "c": unknown everything.
        let mut a1 = Anime::new(AnimeId(1));
        a1.titles.romaji = "b".into();
        a1.duration = Some(12);
        a1.average_score = Some(60);
        a1.popularity = Some(10);
        a1.format = Some(MediaFormat::Movie);
        a1.start_date = FuzzyDate::new(2010, 1, 1);
        a1.episodes = Some(1);
        let mut e1 = entry(1, ListStatus::Current);
        e1.progress = 1;
        e1.repeat = 0;
        e1.score = 50;
        e1.started_at = FuzzyDate::new(2020, 1, 1);
        e1.completed_at = FuzzyDate::new(2020, 2, 1);
        e1.updated_at = 100;
        e1.notes = "alpha".into();
        a1.episodes = Some(4);

        let mut a2 = Anime::new(AnimeId(2));
        a2.titles.romaji = "a".into();
        a2.duration = Some(24);
        a2.mean_score = Some(80);
        a2.popularity = Some(99);
        a2.format = Some(MediaFormat::Tv);
        a2.start_date = FuzzyDate::new(2020, 1, 1);
        a2.episodes = Some(24);
        let mut e2 = entry(2, ListStatus::Current);
        e2.progress = 12;
        e2.repeat = 3;
        e2.score = 90;
        e2.started_at = FuzzyDate::new(2021, 1, 1);
        e2.completed_at = FuzzyDate::new(2021, 2, 1);
        e2.updated_at = 200;
        e2.notes = "Beta".into();

        let mut a3 = Anime::new(AnimeId(3));
        a3.titles.romaji = "c".into();
        a3.duration = Some(0);
        a3.episodes = Some(0);

        let items = [(a1, Some(e1)), (a2, Some(e2)), (a3, None)];
        for key in SortKey::ALL {
            if matches!(key, SortKey::Relevance | SortKey::Title) {
                continue;
            }
            assert_eq!(
                sorted(Sort::new(key, true), &items),
                [1, 2, 3],
                "{key:?} asc"
            );
            assert_eq!(
                sorted(Sort::new(key, false), &items),
                [2, 1, 3],
                "{key:?} desc"
            );
        }
        assert_eq!(sorted(Sort::new(SortKey::Title, true), &items), [2, 1, 3]);
        assert_eq!(sorted(Sort::new(SortKey::Title, false), &items), [3, 1, 2]);
        // Relevance without text: the title decides.
        assert_eq!(sorted(Sort::by(SortKey::Relevance), &items), [2, 1, 3]);
    }

    #[test]
    fn compare_progress_ratio_then_progress_and_title_tiebreak() {
        let mk = |id: u32, title: &str, eps: Option<u32>, progress: u32| {
            let mut a = Anime::new(AnimeId(id));
            a.titles.romaji = title.into();
            a.episodes = eps;
            let mut e = entry(id, ListStatus::Current);
            e.progress = progress;
            (a, Some(e))
        };
        let items = [
            mk(1, "x", Some(12), 6),  // 0.5
            mk(2, "y", Some(24), 12), // 0.5, more progress
            mk(3, "z", None, 1),      // unknown total draws as 0.8
            mk(4, "w", Some(12), 6),  // 0.5, same as 1: title "w" first
        ];
        assert_eq!(
            sorted(Sort::new(SortKey::Progress, true), &items),
            [4, 1, 2, 3]
        );
        // Descending keeps the title tiebreak ascending.
        assert_eq!(
            sorted(Sort::new(SortKey::Progress, false), &items),
            [3, 2, 4, 1]
        );
        // Ties on a key go by title, case-insensitively.
        let mut items: Vec<(Anime, Option<ListEntry>)> = Vec::new();
        for (id, t) in [(1, "beta"), (2, "Alpha"), (3, "gamma")] {
            let mut a = Anime::new(AnimeId(id));
            a.titles.romaji = t.into();
            a.popularity = Some(5);
            items.push((a, None));
        }
        assert_eq!(
            sorted(Sort::new(SortKey::Popularity, false), &items),
            [2, 1, 3]
        );
    }

    // ---- group-by ----

    #[test]
    fn group_by_ids() {
        for g in GroupBy::ALL {
            assert_eq!(GroupBy::from_id(g.id()), Some(g));
            let json = serde_json::to_string(&g).unwrap();
            assert_eq!(json, format!("\"{}\"", g.id()));
        }
        assert_eq!(GroupBy::from_id("bogus"), None);
        assert_eq!(GroupBy::ListStatus.label(), "My list");
    }

    #[test]
    fn groups_in_fixed_order() {
        let today = FuzzyDate::new(2024, 11, 1);
        let mk = |id: u32, f: fn(&mut Anime)| {
            let mut a = Anime::new(AnimeId(id));
            f(&mut a);
            (a, None::<ListGroup>)
        };
        let mut items = vec![
            mk(1, |a| a.format = Some(MediaFormat::Movie)),
            mk(2, |a| {
                a.format = Some(MediaFormat::Tv);
                a.status = Some(AiringStatus::Releasing);
                a.start_date = FuzzyDate::new(2024, 10, 1);
            }),
            mk(3, |_| {}),
            mk(4, |a| {
                a.format = Some(MediaFormat::Tv);
                a.status = Some(AiringStatus::Finished);
            }),
        ];
        items[0].1 = Some(ListGroup::Planning);
        items[3].1 = Some(ListGroup::Watching);
        fn key(i: &(Anime, Option<ListGroup>)) -> (&Anime, Option<ListGroup>) {
            (&i.0, i.1)
        }
        let ids =
            |v: &[(Anime, Option<ListGroup>)]| -> Vec<u32> { v.iter().map(|i| i.0.id.0).collect() };

        let g = group_items(items.clone(), GroupBy::Type, &today, key);
        let labels: Vec<&str> = g.iter().map(|g| g.0).collect();
        assert_eq!(labels, ["TV", "Movie", "Unknown"]);
        assert_eq!(ids(&g[0].1), [2, 4]);

        let g = group_items(items.clone(), GroupBy::ListStatus, &today, key);
        let labels: Vec<&str> = g.iter().map(|g| g.0).collect();
        assert_eq!(labels, ["Watching", "Planning", "Not in list"]);
        assert_eq!(ids(&g[2].1), [2, 3]);

        let g = group_items(items, GroupBy::AiringStatus, &today, key);
        let labels: Vec<&str> = g.iter().map(|g| g.0).collect();
        assert_eq!(labels, ["Airing", "Finished", "Not yet aired"]);
        assert_eq!(ids(&g[2].1), [1, 3]);
    }
}
