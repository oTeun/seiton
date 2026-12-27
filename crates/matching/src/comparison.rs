// Port of Seanime (https://github.com/5rahim/seanime), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Season/special/NC predicates (MATCH-08; port of `internal/util/comparison/filtering.go`).

use crate::text::{atoi, go_lower, go_regex};
use regex::Regex;
use std::sync::LazyLock;

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| go_regex($pat));
    };
}

const ROMAN: &str = r"(i{1,3}|iv|vi?i?i?|ix|x)";

re!(SEASON_ORDINAL, r"\d(st|nd|rd|th) [Ss].*");
re!(SEASON_EXPLICIT, r"season\s*(\d+)");
re!(SEASON_FORMAT, r"\bs0?(\d{1,2})(?:e\d|$|\s|\.)");
re!(SEASON_ORDINAL_NUM, r"(\d+)(?:st|nd|rd|th)\s+season");
re!(ROMAN_1, &format!(r"[\s.]{ROMAN}(?:\s|$|[:,.]|['])"));
re!(ROMAN_2, &format!(r"[\s.]{ROMAN}[.\s]*(?:s\d|e\d|part)"));
re!(
    IGNORED_ROMAN,
    &format!(r"\b((?:act|arc|chapter|saga|hen|part|cour))[\s._:-]+{ROMAN}\b")
);
re!(SEASON_TRAILING_NUM, r"(?:^|\s)(\d{1,2})\s*$");
re!(
    SEASON_PART_COUR,
    r"(?:part|cour|specials?|sp|movie|ova|ona|oad)\s*\d{1,2}\s*$"
);
re!(SEASON_JAPANESE, r"(?:第)?(\d+)\s*期");
re!(
    SEASON_WORD_ORDINAL,
    r"(?i)\b(first|second|third|fourth|fifth|sixth|seventh|eighth|ninth|tenth)\s+season\b"
);

re!(
    SPECIAL_1,
    r"(?i)(^|(?P<show>.*?)[ _.\-(]+)(SP|OAV|OVA|OAD|ONA) ?(?P<ep>\d{1,2})(-(?P<ep2>[0-9]{1,3}))? ?(?P<title>.*)$"
);
re!(SPECIAL_2, r"(?i)[-._( ](OVA|ONA)[-._) ]");
re!(SPECIAL_3, r"(?i)[-._ ](S|SP)(?P<season>(0|00))([Ee]\d)");
// Go's RE2 reads the `[` inside the first class literally; Rust needs it escaped.
re!(SPECIAL_4, r"[-._({\[ ]?(OVA|ONA|OAV|OAD)[])}\-._ ]?");

re!(
    IGNORED_KEYWORDS,
    r"(?i)^\s?[({\[]?\s?(EXTRAS?|OVAS?|OTHERS?|SPECIALS|MOVIES|SEASONS|NC)\s?[])}]?\s?$"
);
re!(
    BATCH_KEYWORDS,
    r"(?i)[({\[]?\s?(EXTRAS|OVAS|OTHERS|SPECIALS|MOVIES|SEASONS|BATCH|COMPLETE|COMPLETE SERIES)\s?[])}]?\s?"
);

re!(
    NC_1,
    r"(?i)(^|(?P<show>.*?)[ _.\-(]+)\b(OP|NCOP|OPED)\b ?(?P<ep>\d{1,2}[a-z]?)? ?([ _.\-)]+(?P<title>.*))?"
);
re!(
    NC_2,
    r"(?i)(^|(?P<show>.*?)[ _.\-(]+)\b(ED|NCED)\b ?(?P<ep>\d{1,2}[a-z]?)? ?([ _.\-)]+(?P<title>.*))?"
);
re!(
    NC_3,
    r"(?i)(^|(?P<show>.*?)[ _.\-(]+)\b(TRAILER|PROMO|PV)\b ?(?P<ep>\d{1,2}) ?([ _.\-)]+(?P<title>.*))?"
);
re!(
    NC_4,
    r"(?i)(^|(?P<show>.*?)[ _.\-(]+)\b(OTHERS?)\b(?P<ep>\d{1,2}) ?[ _.\-)]+(?P<title>.*)"
);
re!(
    NC_5,
    r"(?i)(^|(?P<show>.*?)[ _.\-(]+)\b(CM|COMMERCIAL|AD)\b ?(?P<ep>\d{1,2}) ?([ _.\-)]+(?P<title>.*))?"
);
re!(
    NC_6,
    r"(?i)(^|(?P<show>.*?)[ _.\-(]+)\b(CREDITLESS|NCOP|NCED|OP|ED)\b ?(?P<ep>\d{1,2}[a-z]?)? ?([ _.\-)]+(?P<title>.*))?"
);
re!(NC_7, r"(?i)- ?(Opening|Ending)");
// Seanime misses a number written against it.
re!(NC_8, r"(?i)\bNC(OP|ED)\d");

/// Folder titles that are not anime titles (Seanime `IgnoredFilenames`), compared lowercased.
pub const IGNORED_FILENAMES: &[&str] = &[
    "extra",
    "extras",
    "ova",
    "ovas",
    "ona",
    "onas",
    "oad",
    "oads",
    "other",
    "others",
    "special",
    "specials",
    "movie",
    "movies",
    "season",
    "seasons",
    "batch",
    "complete",
    "complete series",
    "nc",
    "music",
    "mv",
    "trailer",
    "promo",
    "pv",
    "commercial",
    "ad",
    "opening",
    "ending",
    "op",
    "ed",
    "ncop",
    "nced",
    "creditless",
];

pub(crate) fn is_ignored_filename(lower_trimmed: &str) -> bool {
    IGNORED_FILENAMES.contains(&lower_trimmed)
}

fn roman_to_num(s: &str) -> Option<i32> {
    Some(match s {
        "ii" => 2,
        "iii" => 3,
        "iv" => 4,
        "v" => 5,
        "vi" => 6,
        "vii" => 7,
        "viii" => 8,
        "ix" => 9,
        _ => return None,
    })
}

pub(crate) fn ordinal_word_to_num(s: &str) -> Option<i32> {
    Some(match s {
        "first" => 1,
        "second" => 2,
        "third" => 3,
        "fourth" => 4,
        "fifth" => 5,
        "sixth" => 6,
        "seventh" => 7,
        "eighth" => 8,
        "ninth" => 9,
        "tenth" => 10,
        _ => return None,
    })
}

fn capture1<'a>(re: &Regex, s: &'a str) -> Option<&'a str> {
    re.captures(s).and_then(|c| c.get(1)).map(|m| m.as_str())
}

/// Seanime `ValueContainsSeason`.
pub fn value_contains_season(val: &str) -> bool {
    let val = go_lower(val);
    if val.contains('第') || value_contains_special(&val) {
        return false;
    }
    val.contains("season") || SEASON_ORDINAL.is_match(&val)
}

/// Seanime `ExtractSeasonNumber`: season number found in a title, or -1.
///
/// Tries, in order: `season N`, `sN`/`s0N`, `Nth season`, a roman numeral (ignoring those
/// qualified by act/arc/chapter/saga/hen/part/cour), a trailing number 2..=10 not preceded by
/// part/cour/sp/movie/ova..., `N期`, and written-out ordinals ("Second Season").
pub fn extract_season_number(val: &str) -> i32 {
    let val = go_lower(val);

    if let Some(n) = capture1(&SEASON_EXPLICIT, &val).and_then(atoi) {
        return n;
    }
    if let Some(n) = capture1(&SEASON_FORMAT, &val).and_then(atoi)
        && n > 0
        && n < 20
    {
        return n;
    }
    if let Some(n) = capture1(&SEASON_ORDINAL_NUM, &val).and_then(atoi) {
        return n;
    }

    let roman_val = IGNORED_ROMAN.replace_all(&val, "${1}");
    for re in [&*ROMAN_1, &*ROMAN_2] {
        if let Some(m) = capture1(re, &roman_val)
            && let Some(n) = roman_to_num(&go_lower(m))
        {
            return n;
        }
    }

    if let Some(m) = capture1(&SEASON_TRAILING_NUM, &val)
        && !SEASON_PART_COUR.is_match(&val)
        && let Some(n) = atoi(m)
        && (2..=10).contains(&n)
    {
        return n;
    }

    if let Some(n) = capture1(&SEASON_JAPANESE, &val).and_then(atoi) {
        return n;
    }

    if let Some(n) =
        capture1(&SEASON_WORD_ORDINAL, &val).and_then(|w| ordinal_word_to_num(&go_lower(w)))
    {
        return n;
    }

    -1
}

/// Seanime `ValueContainsSpecial` (note: the last pattern is case-sensitive, so "JJK OVA" is a
/// special but "JJK ova" is not).
pub fn value_contains_special(val: &str) -> bool {
    [&*SPECIAL_1, &*SPECIAL_2, &*SPECIAL_3, &*SPECIAL_4]
        .iter()
        .any(|re| re.is_match(val))
}

/// Seanime `ValueContainsIgnoredKeywords`: the whole value is a keyword such as "Extras".
pub fn value_contains_ignored_keywords(val: &str) -> bool {
    IGNORED_KEYWORDS.is_match(val)
}

/// Seanime `ValueContainsBatchKeywords`.
pub fn value_contains_batch_keywords(val: &str) -> bool {
    BATCH_KEYWORDS.is_match(val)
}

/// Seanime `ValueContainsNC`: openings, endings, trailers, commercials...
pub fn value_contains_nc(val: &str) -> bool {
    [
        &*NC_1, &*NC_2, &*NC_3, &*NC_4, &*NC_5, &*NC_6, &*NC_7, &*NC_8,
    ]
    .iter()
    .any(|re| re.is_match(val))
}

/// Opening or ending, for AniDB episode keys (`"OP1"`, `"ED2"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NcType {
    Opening,
    Ending,
}

impl NcType {
    /// AniDB episode prefix.
    pub fn prefix(self) -> &'static str {
        match self {
            NcType::Opening => "OP",
            NcType::Ending => "ED",
        }
    }
}

/// Seanime `ExtractNCType`.
pub fn extract_nc_type(val: &str) -> Option<NcType> {
    for re in [&*NC_1, &*NC_6] {
        if let Some(c) = re.captures(val) {
            let kw = c
                .get(3)
                .map_or(String::new(), |m| m.as_str().to_ascii_uppercase());
            match kw.as_str() {
                // "CREDITLESS" alone cannot tell OP from ED.
                "CREDITLESS" => continue,
                "OP" | "NCOP" | "OPED" => return Some(NcType::Opening),
                "ED" | "NCED" => return Some(NcType::Ending),
                _ => {}
            }
        }
    }
    if NC_2.is_match(val) {
        return Some(NcType::Ending);
    }
    if let Some(m) = capture1(&NC_7, val) {
        match go_lower(m).as_str() {
            "opening" => return Some(NcType::Opening),
            "ending" => return Some(NcType::Ending),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    // filtering_test.go

    #[test]
    fn contains_season() {
        for (i, o) in [
            ("JJK season 2", true),
            ("JJK SEASON 2", true),
            ("Spy x Family 2nd Season", true),
            ("Spy x Family 2ND SEASON", true),
            ("This is a test", false),
            ("JJK season 2 (OVA)", false),
        ] {
            assert_eq!(value_contains_season(i), o, "{i}");
        }
    }

    #[test]
    fn season_number() {
        for (i, o) in [
            ("JJK season 2", 2),
            ("Spy x Family 2nd Season", 2),
            ("Spy X Family", -1),
            ("Overlord III", 3),
            ("Diamond no Ace Act II", -1),
            ("Diamond no Ace Act II Second Season", 2),
            ("Attack on Titan Part II", -1),
            ("Attack on Titan Cour II", -1),
            ("This is a test", -1),
            // extra cases for the remaining branches
            ("Mob Psycho 100 III", 3),
            ("Kono Subarashii Sekai ni Shukufuku wo! 2", 2),
            ("Title Part 2", -1),
            ("Shingeki no Kyojin S2", 2),
            ("Durarara.S01E01", 1),
            ("進撃の巨人 3期", 3),
        ] {
            assert_eq!(extract_season_number(i), o, "{i}");
        }
    }

    #[test]
    fn contains_special() {
        for (i, o) in [
            ("JJK OVA", true),
            ("JJK ova", false),
            ("This is a test", false),
        ] {
            assert_eq!(value_contains_special(i), o, "{i}");
        }
    }

    #[test]
    fn ignored_and_batch_keywords() {
        assert!(value_contains_ignored_keywords("EXTRAS"));
        assert!(value_contains_ignored_keywords("extras"));
        assert!(!value_contains_ignored_keywords("This is a test"));
        assert!(value_contains_batch_keywords("BATCH"));
        assert!(value_contains_batch_keywords("batch"));
        assert!(!value_contains_batch_keywords("This is a test"));
    }

    #[test]
    fn contains_nc() {
        for (i, o) in [
            ("NCOP", true),
            ("ncop", true),
            ("One Piece - 1000 - NCOP", true),
            ("One Piece ED 2", true),
            ("One Piece - NCOP1", true),
            ("One Piece NCED02a", true),
            ("This is a test", false),
            (
                "Himouto.Umaru.chan.S01E02.1080p.BluRay.Opus2.0.x265-smol",
                false,
            ),
            ("Himouto.Umaru.chan.S01E02.1080p.BluRay.x265-smol", false),
            ("One Piece - 1000 - Operation something something", false),
        ] {
            assert_eq!(value_contains_nc(i), o, "{i}");
        }
    }

    #[test]
    fn nc_type() {
        assert_eq!(extract_nc_type("NCOP 01"), Some(NcType::Opening));
        assert_eq!(extract_nc_type("Title - NCED"), Some(NcType::Ending));
        assert_eq!(
            extract_nc_type("Durarara BD - Ending 01"),
            Some(NcType::Ending)
        );
        assert_eq!(extract_nc_type("Title - 01"), None);
    }
}
