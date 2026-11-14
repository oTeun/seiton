// Port of Seanime (https://github.com/5rahim/seanime), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Sorensen-Dice over character bigrams (port of `scanner/efficient_dice.go`).

use crate::text::go_lower;
use std::collections::HashMap;

/// Multiset-bigram Sorensen-Dice coefficient, case-insensitive.
///
/// Edge cases follow Seanime's `EfficientDice`: two empty strings are identical (1.0), one empty
/// string gives 0.0, and a one-character string contributes a single unigram.
pub fn dice(a: &str, b: &str) -> f64 {
    Bigrams::new(&go_lower(a)).dice(&Bigrams::new(&go_lower(b)))
}

/// The bigram multiset of one string, so a string compared against many others is split
/// only once (#260). Case-sensitive: lowercase first, as [`dice`] does, unless the string
/// already is (normalized titles are).
#[derive(Clone, Debug, Default)]
pub struct Bigrams {
    map: HashMap<(char, char), usize>,
    /// Number of bigrams (1 for a one-character string, 0 for the empty one).
    len: usize,
}

impl Bigrams {
    pub fn new(s: &str) -> Self {
        let mut map = HashMap::new();
        let mut chars = s.chars();
        let Some(mut prev) = chars.next() else {
            return Bigrams { map, len: 0 };
        };
        let mut len = 0;
        for c in chars {
            *map.entry((prev, c)).or_insert(0) += 1;
            prev = c;
            len += 1;
        }
        if len == 0 {
            // Seanime hashes a lone rune as (0, rune); it can only equal another lone rune.
            map.insert(('\0', prev), 1);
            len = 1;
        }
        Bigrams { map, len }
    }

    /// Dice coefficient of the two strings; same edge cases as [`dice`].
    pub fn dice(&self, other: &Bigrams) -> f64 {
        if self.len == 0 && other.len == 0 {
            return 1.0;
        }
        if self.len == 0 || other.len == 0 {
            return 0.0;
        }
        // Walk the smaller map.
        let (small, large) = if self.map.len() <= other.map.len() {
            (self, other)
        } else {
            (other, self)
        };
        let inter: usize = small
            .map
            .iter()
            .filter_map(|(g, ca)| large.map.get(g).map(|cb| (*ca).min(*cb)))
            .sum();
        (2 * inter) as f64 / (self.len + other.len) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::{Bigrams, dice};

    // #260: bigrams split once give the same coefficient as `dice` on the two strings.
    #[test]
    fn precomputed_bigrams_agree_with_dice() {
        let words = [
            "",
            "a",
            "b",
            "ab",
            "aa",
            "aaaa",
            "attack on titan",
            "attack on titan 2",
            "shingeki no kyojin",
            "re zero kara hajimeru isekai seikatsu",
            "86 eighty six",
        ];
        for a in words {
            for b in words {
                let d = Bigrams::new(a).dice(&Bigrams::new(b));
                assert_eq!(d, dice(a, b), "{a:?} vs {b:?}");
                assert_eq!(d, Bigrams::new(b).dice(&Bigrams::new(a)), "{a:?} vs {b:?}");
            }
        }
        assert_eq!(Bigrams::new("night").dice(&Bigrams::new("nacht")), 0.25);
    }

    #[test]
    fn edge_cases() {
        assert_eq!(dice("", ""), 1.0);
        assert_eq!(dice("a", ""), 0.0);
        assert_eq!(dice("a", "a"), 1.0);
        assert_eq!(dice("a", "ab"), 0.0);
        assert_eq!(dice("Night", "NIGHT"), 1.0);
    }

    #[test]
    fn multiset() {
        // "aaaa" has bigram aa x3, "aa" has aa x1 -> 2*1/(3+1)
        assert!((dice("aaaa", "aa") - 0.5).abs() < 1e-12);
        // night/nacht share "ht" only: 2*1/(4+4)
        assert!((dice("night", "nacht") - 0.25).abs() < 1e-12);
    }
}
