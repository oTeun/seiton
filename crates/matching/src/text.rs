// Port of Seanime (https://github.com/5rahim/seanime), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Small string helpers with Go semantics (`strings.ToLower`, `strconv.Atoi`, RE2 classes).

use regex::Regex;
use unicode_script::{Script, UnicodeScript};

/// Go `strings.ToLower`: per-rune simple mapping (no multi-char expansions).
pub(crate) fn go_lower(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    s.chars()
        .map(|c| {
            let mut l = c.to_lowercase();
            match (l.next(), l.next()) {
                (Some(x), None) => x,
                // Go maps U+0130 to 'i' (the first rune of the full mapping).
                (Some(x), Some(_)) => x,
                _ => c,
            }
        })
        .collect()
}

/// Go `strconv.Atoi` for a 32-bit result (overflow fails, like `Atoi` on a 32-bit `int` would).
pub(crate) fn atoi(s: &str) -> Option<i32> {
    // Rust's integer parsing accepts exactly Go's syntax: optional sign, then ASCII digits.
    s.parse::<i32>().ok()
}

/// Seanime `util.StringToInt`: cut at the first `.`, then `Atoi` (`"13.5"` -> 13).
pub fn string_to_int(s: &str) -> Option<i32> {
    let s = s.split_once('.').map_or(s, |(a, _)| a);
    atoi(s)
}

/// Compile a Go (RE2) pattern with Go's ASCII-only `\d`, `\s` and `\b` semantics. Rust's `regex`
/// is Unicode-aware by default, which would change e.g. where `\b` matches next to accented
/// letters; parity with Seanime matters because scores depend on these matches.
pub(crate) fn go_regex(pattern: &str) -> Regex {
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('d') => out.push_str("[0-9]"),
            Some('s') => out.push_str(r"[\t\n\x0C\r ]"),
            Some('b') => out.push_str(r"(?-u:\b)"),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    Regex::new(&out).unwrap_or_else(|e| panic!("invalid pattern {pattern:?}: {e}"))
}

/// Seanime `util.IsMostlyLatinString`: more runes in the Unicode Latin script than outside it
/// (digits, spaces and punctuation count as non-Latin).
pub fn is_mostly_latin(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let (mut latin, mut other) = (0usize, 0usize);
    for c in s.chars() {
        if c.script() == Script::Latin {
            latin += 1;
        } else {
            other += 1;
        }
    }
    latin > other
}

/// Seanime `util.IntegerToOrdinal`: `1` -> `"1st"`, `12` -> `"12th"`, `22` -> `"22nd"`.
pub(crate) fn integer_to_ordinal(n: i32) -> String {
    let a = n.unsigned_abs();
    let suffix = match (a % 100, a % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// Roman numerals for 1..=10 (Seanime `intToRoman`), empty otherwise.
pub(crate) fn int_to_roman(n: i32) -> &'static str {
    match n {
        1 => "I",
        2 => "II",
        3 => "III",
        4 => "IV",
        5 => "V",
        6 => "VI",
        7 => "VII",
        8 => "VIII",
        9 => "IX",
        10 => "X",
        _ => "",
    }
}

/// Seanime `util.NormalizeResolution`: canonical `"1080p"`-style label, else the trimmed input.
pub fn normalize_resolution(val: &str) -> String {
    let val = val.trim();
    match extract_resolution_int(val) {
        0 => {
            let l = go_lower(val);
            for (needle, label) in [("360", "360p"), ("240", "240p"), ("144", "144p")] {
                if l.contains(needle) {
                    return label.to_owned();
                }
            }
            val.to_owned()
        }
        n => format!("{n}p"),
    }
}

/// Seanime `util.ExtractResolutionInt`: vertical resolution from free text, 0 if none.
///
/// Seanime ends with a `^\d{3,4}([pP])$` fallback whose capture is the letter, so its `Atoi`
/// always fails and the fallback always yields 0; it is omitted here.
pub fn extract_resolution_int(val: &str) -> u32 {
    let l = go_lower(val);
    let has = |s: &str| l.contains(s);
    if has("4k") || has("2160") {
        2160
    } else if has("2k") || has("1440") {
        1440
    } else if has("1080") {
        1080
    } else if has("720") {
        720
    } else if has("540") {
        540
    } else if has("480") {
        480
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atoi_like_go() {
        assert_eq!(atoi("01"), Some(1));
        assert_eq!(atoi("+5"), Some(5));
        assert_eq!(atoi("-3"), Some(-3));
        assert_eq!(atoi(""), None);
        assert_eq!(atoi("1a"), None);
        assert_eq!(string_to_int("13.5"), Some(13));
        assert_eq!(string_to_int("04'"), None);
    }

    #[test]
    fn ascii_classes() {
        let re = go_regex(r"\bs(\d)\b");
        assert!(re.is_match("s2 x"));
        // Unicode digits are not \d in Go.
        assert!(!re.is_match("s\u{0663}"));
        // é is not a word character for Go's ASCII \b, so "és2" has a boundary before "s".
        assert!(re.is_match("és2"));
    }

    #[test]
    fn latin() {
        assert!(is_mostly_latin("Shingeki no Kyojin"));
        assert!(!is_mostly_latin("進撃の巨人"));
        assert!(!is_mostly_latin("86 2"));
        assert!(!is_mostly_latin(""));
    }

    #[test]
    fn ordinals() {
        assert_eq!(integer_to_ordinal(1), "1st");
        assert_eq!(integer_to_ordinal(2), "2nd");
        assert_eq!(integer_to_ordinal(3), "3rd");
        assert_eq!(integer_to_ordinal(11), "11th");
        assert_eq!(integer_to_ordinal(22), "22nd");
    }

    #[test]
    fn resolutions() {
        // filtering_test.go TestExtractResolutionInt / TestNormalizeResolution
        for (i, o) in [
            ("4K", 2160),
            ("4k", 2160),
            ("2160", 2160),
            ("1080", 1080),
            ("720", 720),
            ("480", 480),
            ("This is a test", 0),
        ] {
            assert_eq!(extract_resolution_int(i), o, "{i}");
        }
        for (i, o) in [
            ("1080p", "1080p"),
            ("1080P", "1080p"),
            ("1920x1080", "1080p"),
            ("4k", "2160p"),
            ("2160p", "2160p"),
            ("720p", "720p"),
            ("540p", "540p"),
            ("480p", "480p"),
            ("Unknown", "Unknown"),
            ("1080", "1080p"),
        ] {
            assert_eq!(normalize_resolution(i), o, "{i}");
        }
    }
}
