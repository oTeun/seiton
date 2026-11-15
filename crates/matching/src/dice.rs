// Port of Seanime (https://github.com/5rahim/seanime), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Sorensen-Dice over character bigrams (port of `scanner/efficient_dice.go`).

use crate::text::go_lower;
use std::cmp::Ordering;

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
///
/// A sorted slice rather than a map: the matcher keeps one per title of every media for as
/// long as its container lives, and two sorted slices intersect without hashing.
#[derive(Clone, Debug, Default)]
pub struct Bigrams {
    /// Distinct bigrams with their counts, sorted by bigram.
    grams: Box<[((char, char), u32)]>,
    /// Number of bigrams (1 for a one-character string, 0 for the empty one).
    len: usize,
}

impl Bigrams {
    pub fn new(s: &str) -> Self {
        let mut chars = s.chars();
        let Some(mut prev) = chars.next() else {
            return Bigrams::default();
        };
        let mut grams = Vec::new();
        for c in chars {
            grams.push(((prev, c), 1));
            prev = c;
        }
        if grams.is_empty() {
            // Seanime hashes a lone rune as (0, rune); it can only equal another lone rune.
            grams.push((('\0', prev), 1));
        }
        let len = grams.len();
        grams.sort_unstable_by_key(|&(g, _)| g);
        // `dedup_by` passes the later element first and drops it on `true`.
        grams.dedup_by(|later, kept| {
            let same = later.0 == kept.0;
            if same {
                kept.1 += 1;
            }
            same
        });
        Bigrams {
            grams: grams.into_boxed_slice(),
            len,
        }
    }

    /// Dice coefficient of the two strings; same edge cases as [`dice`].
    pub fn dice(&self, other: &Bigrams) -> f64 {
        if self.len == 0 && other.len == 0 {
            return 1.0;
        }
        if self.len == 0 || other.len == 0 {
            return 0.0;
        }
        let (a, b) = (&self.grams, &other.grams);
        let (mut i, mut j, mut inter) = (0, 0, 0);
        while i < a.len() && j < b.len() {
            match a[i].0.cmp(&b[j].0) {
                Ordering::Less => i += 1,
                Ordering::Greater => j += 1,
                Ordering::Equal => {
                    inter += a[i].1.min(b[j].1) as usize;
                    i += 1;
                    j += 1;
                }
            }
        }
        (2 * inter) as f64 / (self.len + other.len) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::{Bigrams, dice};
    use std::collections::HashMap;

    /// The implementation before #260 (a hash map per string per call), as the reference.
    fn map_dice(a: &str, b: &str) -> f64 {
        fn grams(s: &str) -> (HashMap<(char, char), usize>, usize) {
            let chars: Vec<char> = s.chars().collect();
            let mut map = HashMap::new();
            if let [c] = chars[..] {
                map.insert(('\0', c), 1);
                return (map, 1);
            }
            for w in chars.windows(2) {
                *map.entry((w[0], w[1])).or_insert(0) += 1;
            }
            (map, chars.len().saturating_sub(1))
        }
        let ((ga, na), (gb, nb)) = (grams(a), grams(b));
        if na == 0 && nb == 0 {
            return 1.0;
        }
        if na == 0 || nb == 0 {
            return 0.0;
        }
        let inter: usize = ga
            .iter()
            .filter_map(|(g, ca)| gb.get(g).map(|cb| (*ca).min(*cb)))
            .sum();
        (2 * inter) as f64 / (na + nb) as f64
    }

    // #260: bigrams split once give the same coefficient as the old per-call implementation.
    #[test]
    fn precomputed_bigrams_agree_with_dice() {
        let words = [
            "",
            "a",
            "b",
            "ab",
            "ba",
            "aa",
            "aaaa",
            "abab",
            "baba",
            "attack on titan",
            "attack on titan 2",
            "titan on attack",
            "shingeki no kyojin",
            "re zero kara hajimeru isekai seikatsu",
            "86 eighty six",
            "見える子ちゃん",
        ];
        for a in words {
            for b in words {
                let d = Bigrams::new(a).dice(&Bigrams::new(b));
                assert_eq!(d, map_dice(a, b), "{a:?} vs {b:?}");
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
