// Port of Seanime (https://github.com/5rahim/seanime), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Title normalization and token helpers (MATCH-06; port of `scanner/title_normalization.go`).

use crate::comparison::{extract_season_number, ordinal_word_to_num};
use crate::text::{atoi, go_lower, go_regex};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| go_regex($pat));
    };
}

re!(SEASON_EXPLICIT, r"(?i)\b(?:season|s|series)\s*0*(\d+)\b");
re!(
    SEASON_ORDINAL,
    r"(?i)\b(\d+)(?:st|nd|rd|th)\s*(?:part|season|series)\b"
);
re!(SEASON_SUFFIX, r"(?i)\b(\d+)\s*(?:期|シーズン)\b");
re!(
    SEASON_WORD_ORDINAL,
    r"(?i)\b(first|second|third|fourth|fifth|sixth|seventh|eighth|ninth|tenth)\s+(?:season)\b"
);
re!(PART_EXPLICIT, r"(?i)\b(?:part|cour)\s*0*(\d+)\b");
re!(
    PART_ORDINAL,
    r"(?i)\b(\d+)(?:st|nd|rd|th)\s*(?:part|cour)\b"
);
re!(
    PART_ROMAN,
    r"(?i)\b(?:part|cour)\s+(i{1,3}|iv|vi?i?i?|ix|x)\b"
);
re!(YEAR_PAREN, r"\((\d{4})\)");
re!(YEAR_STANDALONE, r"\b(19\d{2}|20\d{2})\b");
re!(STANDALONE_NUMBER, r"\b\d+\b$");

/// Words weighted less in token comparisons.
const NOISE_WORDS: &[&str] = &[
    "the",
    "a",
    "an",
    "of",
    "to",
    "in",
    "for",
    "on",
    "with",
    "at",
    "by",
    "from",
    "as",
    "is",
    "it",
    "that",
    "this",
    "be",
    "are",
    "was",
    "were", // japanese particles/common words
    "no",
    "wa",
    "wo",
    "ga",
    "ni",
    "de",
    "ka",
    "mo",
    "ya",
    "e",
    "he", // common anime title words
    "anime",
    "ova",
    "ona",
    "oad",
    "tv",
    "movie",
    "nc",
    "nced",
    "ncop",
    "extras",
    "ending",
    "opening",
    "preview",
    "special",
    "specials",
    "sp",
    "finale",
    "season",
    "uncensored",
    "censored",
    "bluray",
];

/// Tokens stripped when building [`NormalizedTitle::clean_base_title`].
const FORMAT_WORDS: &[&str] = &[
    "ova", "ona", "oad", "oav", "sp", "special", "specials", "movie", "film", "tv", "nc", "nced",
    "ncop", "extras", "opening", "ending", "preview", "finale",
];

/// Roman numerals stripped from base titles (I and X are ambiguous and kept).
fn roman_to_number(s: &str) -> Option<i32> {
    Some(match s {
        "ii" => 2,
        "iii" => 3,
        "iv" => 4,
        "v" => 5,
        "vi" => 6,
        "vii" => 7,
        "viii" => 8,
        "ix" => 9,
        "xi" => 11,
        "xii" => 12,
        "xiii" => 13,
        _ => return None,
    })
}

pub(crate) fn is_noise_word(w: &str) -> bool {
    NOISE_WORDS.contains(&w)
}

/// A title in normalized form plus the season/part/year signals extracted from it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NormalizedTitle {
    pub original: String,
    /// Lowercase ASCII `[a-z0-9 ]` with season/part markers removed; roman numerals kept.
    pub normalized: String,
    /// `normalized` without a trailing number, format words and roman numerals.
    pub clean_base_title: String,
    /// `clean_base_title` without noise words.
    pub denoised_title: String,
    pub tokens: Vec<String>,
    /// -1 when absent (0 for the empty title, like Seanime's zero struct).
    pub season: i32,
    pub part: i32,
    pub year: i32,
    /// Romaji/English/userPreferred title of a media (vs native or synonym).
    pub is_main: bool,
    /// Parent-folder title of a file (penalized in scoring).
    pub is_extra: bool,
}

/// Seanime `NormalizeTitle`.
pub fn normalize_title(title: &str) -> NormalizedTitle {
    if title.is_empty() {
        return NormalizedTitle::default();
    }
    let mut season = extract_season_number(title);
    if season == -1 {
        season = extract_word_ordinal_season(title);
    }
    let normalized = normalize_string(title);
    let (clean_base_title, denoised_title) = compute_clean_base_title(&normalized);
    let tokens = normalized
        .split_ascii_whitespace()
        .map(str::to_owned)
        .collect();
    NormalizedTitle {
        original: title.to_owned(),
        clean_base_title,
        denoised_title,
        tokens,
        season,
        part: extract_part_number(title),
        year: extract_year(title),
        normalized,
        is_main: false,
        is_extra: false,
    }
}

/// Lowercase, transliterate a few characters, drop filler words and punctuation, remove season
/// and part markers, collapse whitespace. The result only contains `[a-z0-9 ]`.
pub fn normalize_string(s: &str) -> String {
    let mut s = go_lower(s)
        .replace('ō', "ou")
        .replace('ū', "uu")
        .replace('@', "a")
        .replace('×', " x ")
        .replace('꞉', ":")
        .replace('＊', " * ");

    for (old, new) in [
        ("the animation", ""),
        ("the", ""),
        ("episode", ""),
        ("oad", "ova"),
        ("oav", "ova"),
        ("specials", "sp"),
        ("special", "sp"),
    ] {
        s = replace_word(&s, old, new);
    }
    s = s.replace("(tv)", "");
    s = replace_word(&s, "&", "and");

    for p in ["'s", "’s", "`s"] {
        s = s.replace(p, " ");
    }
    for q in ['\'', '’', '`', '"', '“', '”'] {
        s = s.replace(q, "");
    }

    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for c in s.chars() {
        let sep = matches!(c, '_' | '.' | '-' | ':' | ';' | ',' | '|');
        let keep = c.is_ascii_lowercase() || c.is_ascii_digit() || c == ' ';
        if sep || !keep {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(c);
            prev_space = c == ' ';
        }
    }

    let mut s = out;
    for re in [
        &*SEASON_EXPLICIT,
        &*SEASON_ORDINAL,
        &*SEASON_WORD_ORDINAL,
        &*SEASON_SUFFIX,
        &*PART_EXPLICIT,
        &*PART_ORDINAL,
        &*PART_ROMAN,
    ] {
        if re.is_match(&s) {
            s = re.replace_all(&s, " ").into_owned();
        }
    }
    collapse_whitespace(&s)
}

/// Replace `old` only where it stands as a whole word (neighbours are not ASCII alphanumeric).
/// Works on bytes like Seanime; `old` is always ASCII so byte offsets stay on char boundaries.
fn replace_word(s: &str, old: &str, new: &str) -> String {
    if s.is_empty() || old.is_empty() {
        return s.to_owned();
    }
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut start = 0;
    while let Some(idx) = s[start..].find(old) {
        let abs = start + idx;
        let end = abs + old.len();
        let start_ok = abs == 0 || !b[abs - 1].is_ascii_alphanumeric();
        let end_ok = end == b.len() || !b[end].is_ascii_alphanumeric();
        if start_ok && end_ok {
            out.push_str(&s[start..abs]);
            out.push_str(new);
            start = end;
        } else {
            out.push_str(&s[start..=abs]);
            start = abs + 1;
        }
    }
    out.push_str(&s[start..]);
    out
}

fn collapse_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for w in s.split([' ', '\t', '\n', '\r']) {
        if !w.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(w);
        }
    }
    out
}

fn compute_clean_base_title(normalized: &str) -> (String, String) {
    let s = STANDALONE_NUMBER.replace(normalized, " ");
    let mut base = Vec::new();
    let mut denoised = Vec::new();
    for t in s.split_whitespace() {
        if FORMAT_WORDS.contains(&t) || roman_to_number(t).is_some() {
            continue;
        }
        if !is_noise_word(t) {
            denoised.push(t);
        }
        base.push(t);
    }
    (base.join(" "), denoised.join(" "))
}

/// Seanime `ExtractPartNumber`: "Part 2", "2nd Cour", "Part II" (not I/X), else -1.
pub fn extract_part_number(val: &str) -> i32 {
    let val = go_lower(val);
    let cap = |re: &Regex| {
        re.captures(&val)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_owned())
    };
    if let Some(n) = cap(&PART_EXPLICIT).as_deref().and_then(atoi) {
        return n;
    }
    if let Some(n) = cap(&PART_ORDINAL).as_deref().and_then(atoi) {
        return n;
    }
    if let Some(r) = cap(&PART_ROMAN) {
        let r = go_lower(&r);
        return roman_to_number(&r).unwrap_or(-1);
    }
    -1
}

fn extract_word_ordinal_season(val: &str) -> i32 {
    SEASON_WORD_ORDINAL
        .captures(val)
        .and_then(|c| c.get(1))
        .and_then(|m| ordinal_word_to_num(&go_lower(m.as_str())))
        .unwrap_or(-1)
}

/// Seanime `ExtractYear`: "(2024)" in 1900..=2100, else the first standalone 19xx/20xx, else -1.
pub fn extract_year(val: &str) -> i32 {
    if let Some(y) = YEAR_PAREN
        .captures(val)
        .and_then(|c| atoi(c.get(1)?.as_str()))
        && (1900..=2100).contains(&y)
    {
        return y;
    }
    YEAR_STANDALONE
        .captures(val)
        .and_then(|c| atoi(c.get(1)?.as_str()))
        .unwrap_or(-1)
}

/// Tokens that are not noise words and longer than one byte.
pub fn significant_tokens<S: AsRef<str>>(tokens: &[S]) -> Vec<&str> {
    tokens
        .iter()
        .map(AsRef::as_ref)
        .filter(|t| !is_noise_word(t) && t.len() > 1)
        .collect()
}

fn is_year_token(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() == 4
        && (t.starts_with("19") || t.starts_with("20"))
        && b[2].is_ascii_digit()
        && b[3].is_ascii_digit()
}

/// Share of `a`'s tokens found in `b`, with noise words weighted 0.3 and years 0.5.
///
/// This and the two functions below take the other side as a set built once per title: the
/// matcher compares each title against many (#260). Tokens are those of a
/// [`NormalizedTitle`], so already lowercase.
pub fn weighted_token_match_ratio(a: &[String], b: &HashSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let (mut total, mut matched) = (0.0, 0.0);
    for t in a {
        let w = if is_noise_word(t) {
            0.3
        } else if is_year_token(t) {
            0.5
        } else {
            1.0
        };
        total += w;
        if b.contains(t) {
            matched += w;
        }
    }
    if total == 0.0 { 0.0 } else { matched / total }
}

/// Every token of `subset` appears in `superset`.
pub fn contains_all_tokens(subset: &[String], superset: &HashSet<String>) -> bool {
    if subset.is_empty() {
        return true;
    }
    if superset.is_empty() {
        return false;
    }
    subset.iter().all(|t| superset.contains(t))
}

/// Some token of `a` that is neither a noise word nor a year appears in `b`.
pub fn has_strong_match(a: &[String], b: &HashSet<String>) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    a.iter()
        .any(|t| !is_noise_word(t) && !is_year_token(t) && b.contains(t))
}

#[cfg(test)]
mod tests {
    use super::*;

    // title_normalization_test.go TestNormalizeTitle
    #[test]
    fn normalize_title_table() {
        // (input, normalized, base, denoised, season, part); 0 = not checked
        let cases: &[(&str, &str, &str, &str, i32, i32)] = &[
            (
                "Attack on Titan",
                "attack on titan",
                "attack on titan",
                "attack titan",
                -1,
                -1,
            ),
            (
                "Attack on Titan Season 2",
                "attack on titan",
                "attack on titan",
                "attack titan",
                2,
                -1,
            ),
            (
                "Attack on Titan Season 3 Part 2",
                "attack on titan",
                "attack on titan",
                "attack titan",
                3,
                2,
            ),
            ("Overlord III", "overlord iii", "overlord", "overlord", 3, 0),
            (
                "Attack on Titan Part II",
                "attack on titan",
                "attack on titan",
                "attack titan",
                -1,
                2,
            ),
            (
                "Mushoku Tensei II Part 2",
                "mushoku tensei ii",
                "mushoku tensei",
                "mushoku tensei",
                2,
                2,
            ),
            (
                "Steins;Gate",
                "steins gate",
                "steins gate",
                "steins gate",
                0,
                0,
            ),
            (
                "Kino's Journey",
                "kino journey",
                "kino journey",
                "kino journey",
                0,
                0,
            ),
            (
                "Persona 4 The Animation",
                "persona 4",
                "persona",
                "persona",
                0,
                0,
            ),
            (
                "86 - Eighty Six",
                "86 eighty six",
                "86 eighty six",
                "86 eighty six",
                0,
                0,
            ),
            (
                "ATTACK ON TITAN",
                "attack on titan",
                "attack on titan",
                "attack titan",
                0,
                0,
            ),
            (
                "The Melancholy of Haruhi Suzumiya",
                "melancholy of haruhi suzumiya",
                "melancholy of haruhi suzumiya",
                "melancholy haruhi suzumiya",
                0,
                0,
            ),
            (
                "One Piece Episode 1000",
                "one piece 1000",
                "one piece",
                "one piece",
                0,
                0,
            ),
            (
                "Attack on Titan OAD",
                "attack on titan ova",
                "attack on titan",
                "attack titan",
                0,
                0,
            ),
        ];
        for &(input, want, base, denoised, season, part) in cases {
            let got = normalize_title(input);
            assert_eq!(got.normalized, want, "{input}: normalized");
            assert_eq!(got.clean_base_title, base, "{input}: base");
            assert_eq!(got.denoised_title, denoised, "{input}: denoised");
            if season != 0 {
                assert_eq!(got.season, season, "{input}: season");
            }
            if part != 0 {
                assert_eq!(got.part, part, "{input}: part");
            }
        }
    }

    #[test]
    fn replace_word_boundaries() {
        assert_eq!(replace_word("the theory of the", "the", ""), " theory of ");
        assert_eq!(replace_word("oadx oad", "oad", "ova"), "oadx ova");
        // Non-ASCII neighbours count as boundaries (Go checks single bytes), ASCII letters not.
        assert_eq!(replace_word("é&é", "&", "and"), "éandé");
        assert_eq!(replace_word("é&b", "&", "and"), "é&b");
    }

    #[test]
    fn years() {
        assert_eq!(extract_year("Flying Witch (2016)"), 2016);
        assert_eq!(extract_year("Evangelion.1.0.2007.1080p"), 2007);
        assert_eq!(extract_year("Title (1850) 1999"), 1999);
        assert_eq!(extract_year("No year"), -1);
    }

    #[test]
    fn parts() {
        assert_eq!(extract_part_number("86 Eighty Six Part 2"), 2);
        assert_eq!(extract_part_number("Title 2nd Cour"), 2);
        assert_eq!(extract_part_number("Title Part I"), -1);
        assert_eq!(extract_part_number("Title"), -1);
    }

    #[test]
    fn empty_title_is_zero() {
        let t = normalize_title("");
        assert_eq!((t.season, t.part, t.year), (0, 0, 0));
    }
}
