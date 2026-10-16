//! Anime list filter syntax (LIST-13, Taiga v1 `media/anime_filter.cpp`).
//!
//! The filter text is split into space-separated terms (double quotes keep spaces). A term
//! `field:[op]value` with a known field and `op` one of `= >= > <= <` filters on that field;
//! every field term must match. Everything else is free text, joined back with single spaces
//! and matched case-insensitively as a substring of any title, synonym or user synonym (the
//! plain LIST-08 filter). So `re:zero` (unknown field) or `Attack on Titan` stay title searches.
//!
//! Fields: `id eps title genre producer tag note type season year rewatch duration score`.
//! Taiga's `debug:watched` is not supported. Deviations: text fields match by substring with no
//! operator and exactly (case-insensitive) with `=`; `season:` compares seasons with `< <= > >=`
//! (`season:>=spring 2020` needs quotes: `season:>="spring 2020"`); `score:` is in the user's
//! score format (`score:>=8` on POINT_10, `score:>=80` on POINT_100); a term whose value is empty
//! (while typing `eps:`) matches everything; a numeric field with a non-numeric value is treated
//! as free text.

use crate::anime::{Anime, AnimeUserSettings};
use crate::entry::ListEntry;
use crate::format::{format_name, format_season};
use crate::score::ScoreFormat;
use crate::season::{Season, SeasonName};

/// Comparison operator of a field term.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterOp {
    /// `field:value` (no operator): substring for text, equality for numbers.
    Contains,
    Eq,
    Gt,
    Ge,
    Lt,
    Le,
}

/// Filterable fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterField {
    Id,
    Episodes,
    Title,
    Genre,
    Producer,
    Tag,
    Note,
    Type,
    Season,
    Year,
    Rewatch,
    Duration,
    Score,
}

impl FilterField {
    fn from_key(key: &str) -> Option<Self> {
        Some(match key.to_ascii_lowercase().as_str() {
            "id" => Self::Id,
            "eps" | "episodes" => Self::Episodes,
            "title" => Self::Title,
            "genre" => Self::Genre,
            "producer" | "studio" => Self::Producer,
            "tag" => Self::Tag,
            "note" | "notes" => Self::Note,
            "type" => Self::Type,
            "season" => Self::Season,
            "year" => Self::Year,
            "rewatch" | "rewatches" => Self::Rewatch,
            "duration" => Self::Duration,
            "score" => Self::Score,
            _ => return None,
        })
    }

    fn is_numeric(self) -> bool {
        matches!(
            self,
            Self::Id | Self::Episodes | Self::Year | Self::Rewatch | Self::Duration | Self::Score
        )
    }
}

/// One `field:[op]value` term. `value` is lowercased.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldTerm {
    pub field: FilterField,
    pub op: FilterOp,
    pub value: String,
    /// Parsed number for numeric fields.
    pub number: Option<f64>,
}

/// A parsed filter: field terms (all must match) plus free text (title substring).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListFilter {
    pub terms: Vec<FieldTerm>,
    /// Lowercased free text; empty = no title condition.
    pub text: String,
}

/// What a filter is matched against.
pub struct FilterItem<'a> {
    pub anime: &'a Anime,
    pub entry: Option<&'a ListEntry>,
    pub user: Option<&'a AnimeUserSettings>,
    /// The title shown in the list (display override or preferred language).
    pub display_title: &'a str,
    pub score_format: ScoreFormat,
}

/// Split on whitespace; double quotes group (and are removed).
pub(crate) fn tokenize(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for ch in input.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

pub(crate) fn split_op(rest: &str) -> (FilterOp, &str) {
    for (prefix, op) in [
        (">=", FilterOp::Ge),
        ("<=", FilterOp::Le),
        ("=", FilterOp::Eq),
        (">", FilterOp::Gt),
        ("<", FilterOp::Lt),
    ] {
        if let Some(v) = rest.strip_prefix(prefix) {
            return (op, v);
        }
    }
    (FilterOp::Contains, rest)
}

impl ListFilter {
    /// Parse filter text. Never fails: anything unrecognized becomes free text.
    pub fn parse(input: &str) -> Self {
        let mut filter = ListFilter::default();
        let mut words: Vec<String> = Vec::new();
        for token in tokenize(input) {
            match Self::parse_term(&token) {
                Some(Some(term)) => filter.terms.push(term),
                Some(None) => {} // known field, empty value: ignored while typing
                None => words.push(token),
            }
        }
        filter.text = words.join(" ").to_lowercase();
        filter
    }

    /// `None` = not a field term; `Some(None)` = field term with an empty value.
    pub(crate) fn parse_term(token: &str) -> Option<Option<FieldTerm>> {
        let (key, rest) = token.split_once(':')?;
        let field = FilterField::from_key(key)?;
        let (op, value) = split_op(rest);
        let value = value.trim().to_lowercase();
        if value.is_empty() {
            return Some(None);
        }
        let number = if field.is_numeric() {
            Some(value.parse::<f64>().ok()?)
        } else {
            None
        };
        Some(Some(FieldTerm {
            field,
            op,
            value,
            number,
        }))
    }

    /// Nothing to filter on.
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty() && self.text.is_empty()
    }

    pub fn matches(&self, item: &FilterItem<'_>) -> bool {
        if !self.text.is_empty() && !title_contains(item, &self.text) {
            return false;
        }
        self.terms.iter().all(|t| t.matches(item))
    }
}

fn title_contains(item: &FilterItem<'_>, needle: &str) -> bool {
    item.display_title.to_lowercase().contains(needle)
        || item
            .anime
            .all_titles_with_user(item.user)
            .any(|t| t.to_lowercase().contains(needle))
}

fn text_match(op: FilterOp, haystack: &str, needle: &str) -> bool {
    let h = haystack.to_lowercase();
    match op {
        FilterOp::Eq => h == needle,
        _ => h.contains(needle),
    }
}

fn num_match(op: FilterOp, actual: f64, wanted: f64) -> bool {
    const EPS: f64 = 1e-9;
    match op {
        FilterOp::Contains | FilterOp::Eq => (actual - wanted).abs() < EPS,
        FilterOp::Gt => actual > wanted + EPS,
        FilterOp::Ge => actual >= wanted - EPS,
        FilterOp::Lt => actual < wanted - EPS,
        FilterOp::Le => actual <= wanted + EPS,
    }
}

/// Normalized type name: "tv short" / "tv_short" / "TV Short" -> "tvshort".
pub(crate) fn type_key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// "spring 2020", "2020 spring", "spring", "2020".
pub(crate) fn parse_season(s: &str) -> Option<Season> {
    let mut season = Season::UNKNOWN;
    for part in s.split_whitespace() {
        if let Ok(y) = part.parse::<u16>() {
            season.year = y;
        } else {
            season.name = Some(match part {
                "winter" => SeasonName::Winter,
                "spring" => SeasonName::Spring,
                "summer" => SeasonName::Summer,
                "fall" | "autumn" => SeasonName::Fall,
                _ => return None,
            });
        }
    }
    (season.name.is_some() || season.year != 0).then_some(season)
}

/// Season comparison key: (year, season index); a missing name compares by year only.
fn season_cmp(op: FilterOp, actual: Season, wanted: Season) -> bool {
    if actual.year == 0 {
        return false;
    }
    let idx = |s: Season| s.name.map(|n| n as u8);
    let a = (actual.year, idx(actual).unwrap_or(0));
    let w = (wanted.year, idx(wanted).unwrap_or(0));
    let (a, w) = if wanted.name.is_none() {
        ((a.0, 0), (w.0, 0))
    } else if wanted.year == 0 {
        // Name only: compare the season within the year.
        ((0, a.1), (0, w.1))
    } else {
        (a, w)
    };
    match op {
        FilterOp::Gt => a > w,
        FilterOp::Ge => a >= w,
        FilterOp::Lt => a < w,
        FilterOp::Le => a <= w,
        FilterOp::Eq | FilterOp::Contains => a == w,
    }
}

/// User score in the display scale of `format` (POINT_10 7, POINT_10_DECIMAL 7.5, ...).
fn display_score(format: ScoreFormat, score: u8) -> f64 {
    let v = score.min(100) as f64;
    match format {
        ScoreFormat::Point100 => v,
        ScoreFormat::Point10Decimal => v / 10.0,
        ScoreFormat::Point10 => (score / 10) as f64,
        ScoreFormat::Point5 => match score {
            0 => 0.0,
            1..=29 => 1.0,
            30..=49 => 2.0,
            50..=69 => 3.0,
            70..=89 => 4.0,
            _ => 5.0,
        },
        ScoreFormat::Point3 => match score {
            0 => 0.0,
            1..=35 => 1.0,
            36..=60 => 2.0,
            _ => 3.0,
        },
    }
}

impl FieldTerm {
    pub fn matches(&self, item: &FilterItem<'_>) -> bool {
        let a = item.anime;
        let e = item.entry;
        let num = |actual: f64| num_match(self.op, actual, self.number.unwrap_or(0.0));
        match self.field {
            FilterField::Id => num(a.id.0 as f64),
            FilterField::Episodes => num(a.total_episodes().unwrap_or(0) as f64),
            FilterField::Year => num(a.season_info().year as f64),
            FilterField::Rewatch => num(e.map_or(0, |e| e.repeat) as f64),
            FilterField::Duration => num(a.duration.unwrap_or(0) as f64),
            FilterField::Score => num(display_score(item.score_format, e.map_or(0, |e| e.score))),
            FilterField::Title => match self.op {
                FilterOp::Eq => std::iter::once(item.display_title)
                    .chain(a.all_titles_with_user(item.user))
                    .any(|t| t.to_lowercase() == self.value),
                _ => title_contains(item, &self.value),
            },
            FilterField::Genre => a.genres.iter().any(|g| text_match(self.op, g, &self.value)),
            FilterField::Producer => a
                .studios
                .iter()
                .chain(&a.producers)
                .any(|p| text_match(self.op, p, &self.value)),
            FilterField::Tag => a
                .tags
                .iter()
                .any(|t| text_match(self.op, &t.name, &self.value)),
            FilterField::Note => e.is_some_and(|e| text_match(self.op, &e.notes, &self.value)),
            FilterField::Type => {
                let want = type_key(&self.value);
                let have = type_key(format_name(a.format));
                match self.op {
                    FilterOp::Eq | FilterOp::Contains => {
                        have == want
                            // AniList enum spellings too ("tv_short" -> "tvshort" already).
                            || a.format.is_some_and(|f| type_key(f.as_str()) == want)
                    }
                    // Ordering makes no sense for types.
                    _ => false,
                }
            }
            FilterField::Season => {
                let actual = a.season_info();
                match self.op {
                    FilterOp::Contains => format_season(&actual, "")
                        .to_lowercase()
                        .contains(&self.value),
                    op => match parse_season(&self.value) {
                        Some(wanted) => season_cmp(op, actual, wanted),
                        None => false,
                    },
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anime::Tag;
    use crate::date::FuzzyDate;
    use crate::enums::{ListStatus, MediaFormat};
    use crate::ids::AnimeId;

    fn anime() -> Anime {
        let mut a = Anime::new(AnimeId(16498));
        a.titles.romaji = "Shingeki no Kyojin".into();
        a.titles.english = "Attack on Titan".into();
        a.synonyms = vec!["AoT".into()];
        a.format = Some(MediaFormat::Tv);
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
        a.studios = vec!["Wit Studio".into()];
        a.producers = vec!["Pony Canyon".into()];
        a
    }

    fn entry() -> ListEntry {
        let mut e = ListEntry::new(AnimeId(16498));
        e.status = ListStatus::Completed;
        e.score = 85;
        e.repeat = 2;
        e.notes = "Rewatch with friends".into();
        e
    }

    fn check(filter: &str, a: &Anime, e: &ListEntry, format: ScoreFormat) -> bool {
        let item = FilterItem {
            anime: a,
            entry: Some(e),
            user: None,
            display_title: "Shingeki no Kyojin",
            score_format: format,
        };
        ListFilter::parse(filter).matches(&item)
    }

    fn m(filter: &str) -> bool {
        check(filter, &anime(), &entry(), ScoreFormat::Point10)
    }

    #[test]
    fn tokenizer_quotes() {
        assert_eq!(tokenize("  a  b "), ["a", "b"]);
        assert_eq!(
            tokenize(r#"genre:"slice of life" x"#),
            ["genre:slice of life", "x"]
        );
        assert_eq!(tokenize(r#""""#), [""]);
        assert!(tokenize("").is_empty());
    }

    #[test]
    fn parse_terms_and_text() {
        let f = ListFilter::parse("Attack eps:>=12 re:zero Titan");
        assert_eq!(f.text, "attack re:zero titan");
        assert_eq!(f.terms.len(), 1);
        assert_eq!(f.terms[0].field, FilterField::Episodes);
        assert_eq!(f.terms[0].op, FilterOp::Ge);
        assert_eq!(f.terms[0].number, Some(12.0));
        // Operators.
        for (s, op) in [
            ("id:1", FilterOp::Contains),
            ("id:=1", FilterOp::Eq),
            ("id:>1", FilterOp::Gt),
            ("id:>=1", FilterOp::Ge),
            ("id:<1", FilterOp::Lt),
            ("id:<=1", FilterOp::Le),
        ] {
            assert_eq!(ListFilter::parse(s).terms[0].op, op, "{s}");
        }
        // Empty value is ignored; bad number is text.
        assert!(ListFilter::parse("eps:").is_empty());
        assert!(ListFilter::parse("eps:>=").is_empty());
        let f = ListFilter::parse("eps:many");
        assert!(f.terms.is_empty());
        assert_eq!(f.text, "eps:many");
        assert!(ListFilter::parse("   ").is_empty());
        // Keys are case-insensitive.
        assert_eq!(ListFilter::parse("GENRE:Action").terms[0].value, "action");
    }

    #[test]
    fn free_text_matches_titles() {
        assert!(m(""));
        assert!(m("attack on"));
        assert!(m("KYOJIN"));
        assert!(m("aot"));
        assert!(!m("naruto"));
        let a = anime();
        let e = entry();
        let user = AnimeUserSettings {
            synonyms: vec!["Titan Show".into()],
            ..Default::default()
        };
        let item = FilterItem {
            anime: &a,
            entry: Some(&e),
            user: Some(&user),
            display_title: "Shingeki no Kyojin",
            score_format: ScoreFormat::Point10,
        };
        assert!(ListFilter::parse("titan show").matches(&item));
    }

    #[test]
    fn numeric_fields() {
        assert!(m("id:16498"));
        assert!(!m("id:1"));
        assert!(m("eps:25"));
        assert!(m("eps:>24 eps:<26"));
        assert!(!m("eps:>25"));
        assert!(m("eps:>=25"));
        assert!(m("eps:<=25"));
        assert!(m("year:2013"));
        assert!(m("year:<2020"));
        assert!(m("rewatch:2"));
        assert!(m("rewatch:>=1"));
        assert!(m("duration:24"));
        assert!(!m("duration:>30"));
        // Unknown counts are 0.
        let mut a = anime();
        a.episodes = None;
        assert!(check("eps:0", &a, &entry(), ScoreFormat::Point10));
    }

    #[test]
    fn score_uses_user_format() {
        assert!(m("score:8"));
        assert!(m("score:>=8"));
        assert!(!m("score:>8"));
        assert!(check("score:85", &anime(), &entry(), ScoreFormat::Point100));
        assert!(check(
            "score:8.5",
            &anime(),
            &entry(),
            ScoreFormat::Point10Decimal
        ));
        assert!(check("score:4", &anime(), &entry(), ScoreFormat::Point5));
        assert!(check("score:3", &anime(), &entry(), ScoreFormat::Point3));
        let mut e = entry();
        e.score = 0;
        assert!(check("score:0", &anime(), &e, ScoreFormat::Point10));
    }

    #[test]
    fn text_fields() {
        assert!(m("title:titan"));
        assert!(m("title:=aot"));
        assert!(!m("title:=titan"));
        assert!(m("genre:action"));
        assert!(m("genre:=drama"));
        assert!(!m("genre:comedy"));
        assert!(m("producer:wit"));
        assert!(m("producer:pony"));
        assert!(m("studio:wit"));
        assert!(m("tag:milit"));
        assert!(m("note:friends"));
        assert!(!m("note:alone"));
        assert!(m(r#"note:"with friends""#));
        // AND of terms and text.
        assert!(m("titan genre:action year:2013"));
        assert!(!m("titan genre:comedy"));
    }

    #[test]
    fn type_field() {
        assert!(m("type:tv"));
        assert!(m("type:TV"));
        assert!(!m("type:movie"));
        let mut a = anime();
        a.format = Some(MediaFormat::TvShort);
        let e = entry();
        assert!(check("type:tv_short", &a, &e, ScoreFormat::Point10));
        assert!(check(r#"type:"tv short""#, &a, &e, ScoreFormat::Point10));
        assert!(!check("type:tv", &a, &e, ScoreFormat::Point10));
        assert!(!m("type:>tv"));
    }

    #[test]
    fn season_field() {
        assert!(m("season:spring"));
        assert!(m("season:2013"));
        assert!(m(r#"season:"spring 2013""#));
        assert!(!m("season:winter"));
        assert!(m(r#"season:>="winter 2013""#));
        assert!(!m(r#"season:>"spring 2013""#));
        assert!(m(r#"season:<="spring 2013""#));
        assert!(m(r#"season:="spring 2013""#));
        assert!(m("season:<2014"));
        assert!(!m("season:>2013"));
        assert!(m("season:>winter"));
        assert!(!m("season:<winter"));
        assert!(!m("season:>bogus"));
        let mut a = Anime::new(AnimeId(1));
        a.titles.romaji = "X".into();
        assert!(!check("season:>2000", &a, &entry(), ScoreFormat::Point10));
    }

    #[test]
    fn note_without_entry() {
        let a = anime();
        let item = FilterItem {
            anime: &a,
            entry: None,
            user: None,
            display_title: "x",
            score_format: ScoreFormat::Point10,
        };
        assert!(!ListFilter::parse("note:x").matches(&item));
        assert!(ListFilter::parse("rewatch:0").matches(&item));
    }
}
