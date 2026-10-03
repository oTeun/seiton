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
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let (ga, na) = grams(&go_lower(a));
    let (gb, nb) = grams(&go_lower(b));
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

fn grams(s: &str) -> (HashMap<(char, char), usize>, usize) {
    let chars: Vec<char> = s.chars().collect();
    let mut map = HashMap::new();
    if chars.len() < 2 {
        if let [c] = chars[..] {
            // Seanime hashes a lone rune as (0, rune); it can only equal another lone rune.
            map.insert(('\0', c), 1);
            return (map, 1);
        }
        return (map, 0);
    }
    for w in chars.windows(2) {
        *map.entry((w[0], w[1])).or_insert(0) += 1;
    }
    (map, chars.len() - 1)
}

#[cfg(test)]
mod tests {
    use super::dice;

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
