// Port of habari v0.1.12 (https://github.com/5rahim/habari), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! String helpers (port of `utils.go`).

use regex::Regex;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

pub(crate) const YEAR_MIN: i64 = 1900;
pub(crate) const YEAR_MAX: i64 = 2050;

/// Go `strconv.Atoi` equivalent (64-bit `int`).
pub(crate) fn atoi(s: &str) -> Option<i64> {
    s.parse::<i64>().ok()
}

pub(crate) fn is_number(s: &str) -> bool {
    atoi(s).is_some()
}

/// `^\d+$` (Go's `\d` is ASCII-only).
pub(crate) fn is_digits_only(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `^(?i)\d+((x(\d{1,2}))|(v\d)|[abc])?(')?$`
pub(crate) fn is_number_like(s: &str) -> bool {
    let b = s.as_bytes();
    let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return false;
    }
    let mut rest = &b[digits..];
    if let Some((&b'\'', r)) = rest.split_last() {
        rest = r;
    }
    match rest {
        [] => true,
        [c] => matches!(c.to_ascii_lowercase(), b'a' | b'b' | b'c'),
        [x, d @ ..] if x.eq_ignore_ascii_case(&b'x') => {
            (1..=2).contains(&d.len()) && d.iter().all(|c| c.is_ascii_digit())
        }
        [v, d] if v.eq_ignore_ascii_case(&b'v') => d.is_ascii_digit(),
        _ => false,
    }
}

pub(crate) fn is_number_or_like(s: &str) -> bool {
    is_number(s) || is_number_like(s)
}

pub(crate) fn is_number_zero_padded(s: &str) -> bool {
    if s.len() < 2 {
        return false;
    }
    if !is_number(s) && !is_number_like(s) {
        return false;
    }
    s.starts_with('0')
}

/// Simple case folding used by Go's `(?i)` for the ASCII letters we care about
/// (`s` also matches U+017F, like Go's regexp).
fn fold_eq(c: char, want: char) -> bool {
    c.eq_ignore_ascii_case(&want) || (want == 's' && c == '\u{17F}')
}

/// Ordinal numbers: "first".."ninth" or `^(?i)\d+(st|nd|rd|th)$`.
pub(crate) fn is_ordinal_number(s: &str) -> bool {
    const WORDS: [&str; 9] = [
        "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth",
    ];
    if WORDS.iter().any(|w| go_lower_eq(s, w)) {
        return true;
    }
    let digits = s.bytes().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return false;
    }
    let mut it = s[digits..].chars();
    let (Some(a), Some(b), None) = (it.next(), it.next(), it.next()) else {
        return false;
    };
    (fold_eq(a, 's') && fold_eq(b, 't'))
        || (fold_eq(a, 'n') && fold_eq(b, 'd'))
        || (fold_eq(a, 'r') && fold_eq(b, 'd'))
        || (fold_eq(a, 't') && fold_eq(b, 'h'))
}

/// `strings.ToLower(s) == lower` for an already lower-case `lower`.
fn go_lower_eq(s: &str, lower: &str) -> bool {
    if s.is_ascii() {
        s.eq_ignore_ascii_case(lower)
    } else {
        go_lower(s) == lower
    }
}

/// Ordinal string to number ("5th" -> 5, "first" -> 1).
pub(crate) fn get_number_from_ordinal(s: &str) -> Option<i64> {
    let n = match go_lower(s).as_str() {
        "1st" | "first" => 1,
        "2nd" | "second" => 2,
        "3rd" | "third" => 3,
        "4th" | "fourth" => 4,
        "5th" | "fifth" => 5,
        "6th" | "sixth" => 6,
        "7th" | "seventh" => 7,
        "8th" | "eighth" => 8,
        "9th" | "ninth" => 9,
        "10th" | "tenth" => 10,
        _ => return None,
    };
    Some(n)
}

/// 8 hexadecimal characters.
pub(crate) fn is_crc32(s: &str) -> bool {
    s.len() == 8 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

static RESOLUTION_RE: LazyLock<Regex> = LazyLock::new(|| {
    // Verbatim from habari (including the quirky `\\u00D7` inside the class,
    // which in Go's raw string means the literal characters `\`, `u`, `0`, `0`, `D`, `7`).
    Regex::new(r"[0-9]{3,4}([pP]|[×xX\\u00D7][0-9]{3,4})$").expect("valid regex")
});

pub(crate) fn is_resolution(s: &str) -> bool {
    // Cheap pre-filter: the pattern is anchored at the end.
    match s.as_bytes().last() {
        Some(b) if b.is_ascii_digit() || *b == b'p' || *b == b'P' => RESOLUTION_RE.is_match(s),
        _ => false,
    }
}

pub(crate) fn is_year_number(s: &str) -> bool {
    atoi(s).is_some_and(|n| (YEAR_MIN..=YEAR_MAX).contains(&n))
}

/// Go `strings.ToLower` (per-rune simple mapping).
pub(crate) fn go_lower(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    s.chars()
        .map(|c| {
            let mut l = c.to_lowercase();
            match (l.next(), l.next()) {
                (Some(x), None) => x,
                _ => c,
            }
        })
        .collect()
}

/// Go `strings.ToUpper` (per-rune simple mapping: multi-char expansions such as
/// `ß` -> `SS` are not applied, unlike Rust's `str::to_uppercase`).
pub(crate) fn go_upper(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_uppercase();
    }
    s.chars().map(upper_char).collect()
}

fn upper_char(c: char) -> char {
    let mut u = c.to_uppercase();
    match (u.next(), u.next()) {
        (Some(x), None) => x,
        _ => c,
    }
}

/// `strings.ToUpper(a) == strings.ToUpper(b)`.
pub(crate) fn eq_upper(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(b)
    } else {
        go_upper(a) == go_upper(b)
    }
}

/// NFC-normalize then upper-case (habari's `normalize`).
pub(crate) fn normalize(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_uppercase();
    }
    text.nfc().map(upper_char).collect()
}

/// `s[n:]` with Go's byte semantics: when `n` splits a multi-byte character the leading
/// continuation bytes are invalid UTF-8 in Go (and become U+FFFD when encoded to JSON), so they
/// are replaced by U+FFFD here.
pub(crate) fn slice_from_bytes(s: &str, n: usize) -> std::borrow::Cow<'_, str> {
    match s.get(n..) {
        Some(rest) => std::borrow::Cow::Borrowed(rest),
        None => String::from_utf8_lossy(s.as_bytes().get(n..).unwrap_or_default()),
    }
}

/// Go's `strings.TrimSpace`.
pub(crate) fn trim_space(s: &str) -> &str {
    s.trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_like() {
        let tests = [
            ("01", true),
            ("01v2", true),
            ("01x10", true),
            ("05'", true),
            ("1234v", false),
            ("1234z", false),
            ("test123", false),
            ("1234Xv2", false),
            ("125X'12", false),
            ("12A34X", false),
            ("", false),
            // extra edge cases of the regex
            ("03B", true),
            ("1x123", false),
            ("1v22", false),
            ("x1", false),
        ];
        for (input, want) in tests {
            assert_eq!(is_number_like(input), want, "is_number_like({input:?})");
        }
    }

    #[test]
    fn ordinal_number() {
        let tests = [
            ("1st", true),
            ("2nd", true),
            ("3rd", true),
            ("4th", true),
            ("60th", true),
            ("1234v", false),
            ("1234z", false),
            ("test123", false),
            ("1234Xv2", false),
            ("125X'12", false),
            ("12A34X", false),
            ("", false),
            ("First", true),
            ("ninth", true),
            ("tenth", false),
        ];
        for (input, want) in tests {
            assert_eq!(
                is_ordinal_number(input),
                want,
                "is_ordinal_number({input:?})"
            );
        }
    }

    #[test]
    fn resolution() {
        let tests = [
            ("1920x1080", true),
            ("720p", true),
            ("1080P", true),
            ("1280x720", true),
            ("FalseResolution1000x", false),
            ("FalseResolutionp", false),
            ("FalseResolutionP", false),
            ("", false),
            ("1280\u{d7}720", true),
        ];
        for (input, want) in tests {
            assert_eq!(is_resolution(input), want, "is_resolution({input:?})");
        }
    }

    #[test]
    fn go_case_mapping_is_per_rune() {
        // Go's ToUpper keeps 'ß' (no simple upper-case mapping); Rust's would give "SS".
        assert_eq!(go_upper("straße"), "STRAßE");
        assert_eq!(normalize("e\u{301}"), "\u{c9}");
    }

    #[test]
    fn numbers() {
        assert!(is_number("01") && is_number("-3") && !is_number("1.5") && !is_number(""));
        assert!(is_number_zero_padded("01") && !is_number_zero_padded("1"));
        assert!(is_year_number("1999") && !is_year_number("1899") && !is_year_number("2051"));
        assert!(is_crc32("4863FBE8") && !is_crc32("4863FBEG") && !is_crc32("4863FBE"));
        assert_eq!(get_number_from_ordinal("Tenth"), Some(10));
        assert_eq!(get_number_from_ordinal("11th"), None);
    }
}
