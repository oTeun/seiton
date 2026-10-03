// Port of habari v0.1.12 (https://github.com/5rahim/habari), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Tokenizer (port of `tokenizer.go`).

use crate::token::{TokenCategory, TokenKind};
use crate::token_manager::Tokens;
use crate::utils::{
    is_crc32, is_number, is_number_like, is_ordinal_number, is_resolution, is_year_number,
};

const BRACKETS: [(char, char); 7] = [
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('\u{300C}', '\u{300D}'),
    ('\u{300E}', '\u{300F}'),
    ('\u{3010}', '\u{3011}'),
    ('\u{FF08}', '\u{FF09}'),
];
const SEPARATORS: [char; 10] = [
    '-', '+', '~', '&', '\u{2010}', '\u{2011}', '\u{2012}', '\u{2013}', '\u{2014}', '\u{2015}',
];
const DELIMITERS: [char; 5] = [' ', '_', '.', '|', ','];

/// Converts full-width ASCII variants (U+FF01..U+FF5E) to ASCII.
fn normalize_full_width(c: char) -> char {
    if ('\u{FF01}'..='\u{FF5E}').contains(&c) {
        char::from_u32(c as u32 - 0xFEE0).unwrap_or(c)
    } else {
        c
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RuneClass {
    Opening,
    Closing,
    Separator,
    Delimiter,
    Unknown,
    /// habari uses NUL as the "unset" marker so a NUL rune is silently dropped
    /// (and ends any running unknown sequence).
    Nul,
}

fn classify(c: char) -> RuneClass {
    if c == '\0' {
        return RuneClass::Nul;
    }
    for (open, close) in BRACKETS {
        if c == open {
            return RuneClass::Opening;
        }
        if c == close {
            return RuneClass::Closing;
        }
    }
    if SEPARATORS.contains(&c) {
        return RuneClass::Separator;
    }
    if DELIMITERS.contains(&c) {
        return RuneClass::Delimiter;
    }
    RuneClass::Unknown
}

/// `"[hello] world"` -> `"[", "hello", "]", " ", "world"`
pub(crate) fn tokenize(filename: &str) -> Tokens {
    let mut toks = Tokens::with_capacity(filename.len() / 3 + 4);

    // Merge runs of "unknown" characters, emit one token for every other character.
    let mut run = String::new();
    for c in filename.chars().map(normalize_full_width) {
        let class = classify(c);
        if class == RuneClass::Unknown {
            run.push(c);
            continue;
        }
        if !run.is_empty() {
            toks.push_new(std::mem::take(&mut run), TokenCategory::Unknown);
        }
        let category = match class {
            RuneClass::Opening => TokenCategory::OpeningBracket,
            RuneClass::Closing => TokenCategory::ClosingBracket,
            RuneClass::Separator => TokenCategory::Separator,
            RuneClass::Delimiter => TokenCategory::Delimiter,
            RuneClass::Unknown | RuneClass::Nul => continue,
        };
        let mut buf = [0u8; 4];
        toks.push_new(&*c.encode_utf8(&mut buf), category);
    }
    if !run.is_empty() {
        toks.push_new(run, TokenCategory::Unknown);
    }

    identify_enclosed(&mut toks);
    identify_token_kinds(&mut toks);
    toks
}

/// Marks tokens between matching brackets as enclosed.
fn identify_enclosed(toks: &mut Tokens) {
    let mut opening: Option<(usize, char)> = None;
    for i in 0..toks.v.len() {
        let t = &toks.v[i];
        if t.is_opening_bracket() {
            if opening.is_none() {
                opening = Some((i, t.value.chars().next().unwrap_or('\0')));
            }
            continue;
        }
        let Some((open_idx, open_char)) = opening else {
            continue;
        };
        // A closing parenthesis inside another kind of bracket is treated as enclosed content.
        let is_parenthesis = (t.value == "(" || t.value == ")") && open_char != '(';
        if t.is_unknown() || is_parenthesis {
            continue;
        }
        if t.is_closing_bracket() && is_matching_closing_bracket(open_char, &t.value) {
            opening = None;
            for e in &mut toks.v[open_idx + 1..i] {
                if e.is_unknown() || (e.value == ")" && open_char != '(') {
                    e.enclosed = true;
                }
            }
        }
    }
}

fn identify_token_kinds(toks: &mut Tokens) {
    for t in &mut toks.v {
        let v = t.value.as_str();
        t.kind = if is_crc32(v) {
            TokenKind::Crc32
        } else if is_resolution(v) {
            TokenKind::PossibleVideoRes
        } else if is_number(v) {
            if is_year_number(v) {
                TokenKind::Year
            } else {
                TokenKind::Number
            }
        } else if is_number_like(v) {
            TokenKind::NumberLike
        } else if is_ordinal_number(v) {
            TokenKind::OrdinalNumber
        } else if v.chars().nth(1).is_some() {
            TokenKind::Word
        } else {
            TokenKind::Character
        };
    }
}

/// True if `bracket` closes `opening_bracket`.
pub(crate) fn is_matching_closing_bracket(opening_bracket: char, bracket: &str) -> bool {
    BRACKETS
        .iter()
        .find(|(o, _)| *o == opening_bracket)
        .is_some_and(|(_, c)| {
            let mut it = bracket.chars();
            it.next() == Some(*c) && it.next().is_none()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::Token;

    fn check_enclosed(tkns: &Tokens) {
        for (idx, t) in tkns.v.iter().enumerate() {
            if t.value == "ENCLOSED" {
                assert!(t.enclosed, "expected token to be enclosed at index {idx}");
            }
            if t.value == "ABC" {
                assert!(
                    !t.enclosed,
                    "expected token not to be enclosed at index {idx}"
                );
            }
        }
    }

    #[test]
    fn enclosed_detection() {
        check_enclosed(&tokenize("[ENCLOSED] ABC ABC ABC (ENCLOSED) [ENCLOSED]"));
        check_enclosed(&tokenize("[ENCLOSED (ENCLOSED] ABC ABC [ENCLOSED]"));
        check_enclosed(&tokenize(
            "[ENCLOSED (ENCLOSED) ENCLOSED ENCLOSED [ENCLOSED]",
        ));
        check_enclosed(&tokenize("[ENCLOSED] (ENCLOSED) ABC ABC [ABC ABC"));
    }

    #[test]
    fn categories() {
        let tkns = tokenize("[enclosed] abc-abc.mkv");
        let expected = [
            TokenCategory::OpeningBracket, // [
            TokenCategory::Unknown,        // enclosed
            TokenCategory::ClosingBracket, // ]
            TokenCategory::Delimiter,      // " "
            TokenCategory::Unknown,        // abc
            TokenCategory::Separator,      // -
            TokenCategory::Unknown,        // abc
            TokenCategory::Delimiter,      // .
            TokenCategory::Unknown,        // mkv
        ];
        assert_eq!(tkns.len(), expected.len());
        for (t, c) in tkns.v.iter().zip(expected) {
            assert_eq!(t.category, c, "{t:?}");
        }
    }

    #[test]
    fn kinds() {
        let tkns = tokenize("01 ABC 01v3 2024 1080p");
        let expected = [
            TokenKind::Number,
            TokenKind::Character,
            TokenKind::Word,
            TokenKind::Character,
            TokenKind::NumberLike,
            TokenKind::Character,
            TokenKind::Year,
            TokenKind::Character,
            TokenKind::PossibleVideoRes,
        ];
        assert_eq!(tkns.len(), expected.len());
        for (t, k) in tkns.v.iter().zip(expected) {
            assert_eq!(t.kind, k, "{t:?}");
        }
    }

    #[test]
    fn matching_closing_bracket() {
        assert!(is_matching_closing_bracket('[', "]"));
        assert!(!is_matching_closing_bracket('[', ")"));
        assert!(is_matching_closing_bracket('\u{300C}', "\u{300D}"));
    }

    #[test]
    fn full_width_is_normalized() {
        // full-width parentheses/digits become ASCII, other full-width chars stay
        let tkns = tokenize("\u{ff3b}a\u{ff3d} \u{ff11}\u{ff12}\u{ff08}END\u{ff09}");
        let values: Vec<&str> = tkns.v.iter().map(|t: &Token| t.value.as_str()).collect();
        assert_eq!(values, ["[", "a", "]", " ", "12", "(", "END", ")"]);
    }

    #[test]
    fn corner_brackets() {
        let tkns = tokenize("\u{3010}MMZYSUB\u{3011}\u{300C}x\u{300D}");
        assert_eq!(tkns.len(), 6);
        assert!(tkns.v[1].enclosed);
    }
}
