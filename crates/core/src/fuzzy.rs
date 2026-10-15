//! A small fuzzy matcher for the command palette (UI-20) and the list's find box (LIST-08).
//! Pure; no gpui.
//!
//! Every whitespace-separated query term must appear in the candidate as a
//! case-insensitive subsequence. Scores reward prefixes, word starts and consecutive
//! runs and penalise gaps, so "fma" ranks "Fullmetal Alchemist" above
//! "Fumetsu no Anata e".

/// A successful match: higher `score` is better; `positions` are the matched char
/// indices of the candidate (ascending), for highlighting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub score: i32,
    pub positions: Vec<usize>,
}

fn is_boundary(prev: Option<char>, c: char) -> bool {
    match prev {
        None => true,
        Some(p) => {
            !p.is_alphanumeric() && c.is_alphanumeric()
                || (p.is_lowercase() && c.is_uppercase())
                || (p.is_alphabetic() != c.is_alphabetic() && c.is_alphanumeric())
        }
    }
}

/// Score one term against the candidate's chars. Greedy from the best start: tries
/// every occurrence of the first char and keeps the best result.
fn match_term(term: &[char], cand: &[char], lower: &[char]) -> Option<Match> {
    let first = *term.first()?;
    let mut best: Option<Match> = None;
    for start in (0..lower.len()).filter(|&i| lower[i] == first) {
        let mut positions = Vec::with_capacity(term.len());
        let mut score = 0i32;
        let mut ci = start;
        let mut prev_match: Option<usize> = None;
        let mut ok = true;
        for &tc in term {
            // Prefer a word-start occurrence ahead over the next raw occurrence when
            // the run is broken anyway.
            let next = (ci..lower.len()).find(|&i| lower[i] == tc);
            let Some(mut at) = next else {
                ok = false;
                break;
            };
            let consecutive = prev_match.is_some_and(|p| p + 1 == at);
            if !consecutive
                && let Some(ws) = (at..lower.len()).find(|&i| {
                    lower[i] == tc && is_boundary(i.checked_sub(1).map(|j| cand[j]), cand[i])
                })
            {
                at = ws;
            }
            let boundary = is_boundary(at.checked_sub(1).map(|j| cand[j]), cand[at]);
            score += 10;
            if at == 0 {
                score += 15;
            }
            if boundary {
                score += 12;
            }
            match prev_match {
                Some(p) if p + 1 == at => score += 14,
                Some(p) => score -= ((at - p - 1) as i32).min(10),
                None => score -= (at as i32).min(12),
            }
            positions.push(at);
            prev_match = Some(at);
            ci = at + 1;
        }
        if ok && best.as_ref().is_none_or(|b| score > b.score) {
            best = Some(Match { score, positions });
        }
    }
    best
}

/// Match `query` against `candidate`. An empty query matches everything with score 0.
pub fn fuzzy_match(query: &str, candidate: &str) -> Option<Match> {
    let cand: Vec<char> = candidate.chars().collect();
    let lower: Vec<char> = cand
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let mut total = Match {
        score: 0,
        positions: Vec::new(),
    };
    for term in query.split_whitespace() {
        let term: Vec<char> = term.chars().flat_map(char::to_lowercase).collect();
        let m = match_term(&term, &cand, &lower)?;
        total.score += m.score;
        total.positions.extend(m.positions);
    }
    total.positions.sort_unstable();
    total.positions.dedup();
    // Exact (case-insensitive) equality beats everything else.
    if !query.trim().is_empty() && candidate.trim().eq_ignore_ascii_case(query.trim()) {
        total.score += 100;
    }
    // Shorter candidates win ties.
    total.score -= (cand.len() as i32 / 8).min(8);
    Some(total)
}

/// Best match of `query` over several names of one item (e.g. romaji, English and
/// native titles), with the index of the name that matched.
pub fn best_of<'a>(
    query: &str,
    names: impl IntoIterator<Item = &'a str>,
) -> Option<(usize, Match)> {
    names
        .into_iter()
        .enumerate()
        .filter_map(|(i, n)| fuzzy_match(query, n).map(|m| (i, m)))
        .max_by_key(|(i, m)| (m.score, std::cmp::Reverse(*i)))
}

/// Rank `candidates` by score (stable for equal scores) and keep at most `limit`.
pub fn rank<T>(query: &str, candidates: Vec<(T, String)>, limit: usize) -> Vec<(T, Match)> {
    let mut scored: Vec<(usize, T, Match)> = candidates
        .into_iter()
        .enumerate()
        .filter_map(|(i, (t, s))| fuzzy_match(query, &s).map(|m| (i, t, m)))
        .collect();
    scored.sort_by(|a, b| b.2.score.cmp(&a.2.score).then(a.0.cmp(&b.0)));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, t, m)| (t, m))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(q: &str, c: &str) -> i32 {
        fuzzy_match(q, c).map_or(i32::MIN, |m| m.score)
    }

    #[test]
    fn subsequence_is_required() {
        assert!(fuzzy_match("fma", "Fullmetal Alchemist").is_some());
        assert!(fuzzy_match("xyz", "Fullmetal Alchemist").is_none());
        assert!(fuzzy_match("tsal", "Fullmetal").is_none(), "order matters");
    }

    #[test]
    fn empty_query_matches_everything() {
        assert_eq!(
            fuzzy_match("", "anything").map(|m| m.positions),
            Some(vec![])
        );
    }

    #[test]
    fn case_insensitive_and_unicode_safe() {
        assert!(fuzzy_match("SHIN", "Shingeki no Kyojin").is_some());
        assert!(fuzzy_match("進撃", "進撃の巨人").is_some());
        assert_eq!(fuzzy_match("ki", "Kyojin").unwrap().positions, vec![0, 4]);
    }

    #[test]
    fn word_starts_and_prefixes_rank_higher() {
        assert!(score("fma", "Fullmetal Alchemist") > score("fma", "Fumetsu no Anata e"));
        assert!(score("set", "Settings") > score("set", "Reset filters"));
        assert!(score("sync", "Synchronize") > score("sync", "Async thing"));
    }

    #[test]
    fn consecutive_runs_beat_scattered_letters() {
        assert!(score("play", "Play next episode") > score("play", "Pause later yearly"));
    }

    #[test]
    fn every_term_must_match() {
        assert!(fuzzy_match("one piece", "One Piece Film Red").is_some());
        assert!(fuzzy_match("one bleach", "One Piece").is_none());
        // Terms may match in any order.
        assert!(fuzzy_match("piece one", "One Piece").is_some());
    }

    #[test]
    fn exact_match_wins() {
        assert!(score("home", "Home") > score("home", "Homeroom heroes"));
    }

    #[test]
    fn best_of_picks_the_matching_name() {
        let (i, _) = best_of("attack", ["Shingeki no Kyojin", "Attack on Titan"]).unwrap();
        assert_eq!(i, 1);
        assert!(best_of("zzz", ["a", "b"]).is_none());
    }

    #[test]
    fn rank_orders_and_limits() {
        let got = rank(
            "set",
            vec![
                (1, "Reset filters".to_string()),
                (2, "Settings".to_string()),
                (3, "Nothing".to_string()),
            ],
            5,
        );
        let ids: Vec<i32> = got.iter().map(|(t, _)| *t).collect();
        assert_eq!(ids, vec![2, 1]);
        assert_eq!(rank("", vec![(1, "a".into()), (2, "b".into())], 1).len(), 1);
    }
}
