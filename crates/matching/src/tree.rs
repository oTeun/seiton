// Port of Seanime (https://github.com/5rahim/seanime), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Episode mapping input, media trees and absolute -> relative episode numbers (port of
//! `api/anilist/media_tree.go`, `scanner/media_tree_analysis.go` and `FindDiscrepancy` from
//! `library/anime/entry.go`).

use seiton_core::{AiringStatus, Anime, AnimeId, MediaFormat, RelationType};
use std::collections::{HashSet, VecDeque};

/// First main episode of a media in the mapping provider's data (AniZip `episodes["1"]`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FirstEpisode {
    /// Season-relative number (can exceed 1 for a "Part 2" that continues a season).
    pub episode_number: u32,
    /// Absolute number across the franchise (0 = unknown).
    pub absolute_episode_number: u32,
    /// `YYYY-MM-DD`.
    pub air_date: Option<String>,
}

/// What the hydrator needs from an episode mapping (MATCH-23). Built by the caller from the
/// cached AniZip document (`seiton_mapping::AnimeMapping`) so this crate stays IO-free.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EpisodeMapping {
    /// Main episode count (AniZip `episodeCount`).
    pub main_episode_count: u32,
    /// `episodes["1"]`, if present.
    pub first_episode: Option<FirstEpisode>,
    /// Numbers of the specials present (`"S1"` -> 1).
    pub specials: Vec<u32>,
}

impl EpisodeMapping {
    pub fn has_special(&self, n: u32) -> bool {
        self.specials.contains(&n)
    }

    /// Absolute-numbering offset (`first.absolute - 1`, 0 if unknown).
    pub fn offset(&self) -> u32 {
        match &self.first_episode {
            Some(f) if f.absolute_episode_number > 0 => f.absolute_episode_number - 1,
            _ => 0,
        }
    }

    /// "Part 2" range: the media continues a season, so file numbers
    /// `first.episode_number..=first.episode_number + count - 1` are season-relative.
    fn part_range(&self, main_count: i64) -> Option<(i64, i64)> {
        let f = self.first_episode.as_ref()?;
        let (ep, abs) = (
            i64::from(f.episode_number),
            i64::from(f.absolute_episode_number),
        );
        // An unknown absolute number (0) never makes a part range (#245).
        (ep > 1 && abs > 0 && abs - ep > 1).then(|| (ep, ep + main_count - 1))
    }
}

/// A media of a prequel/sequel tree, with what the analysis needs.
#[derive(Clone, Debug, PartialEq)]
pub struct TreeMedia {
    pub id: AnimeId,
    pub format: Option<MediaFormat>,
    /// Seanime `GetCurrentEpisodeCount` (-1 unknown).
    pub current_episode_count: i32,
}

impl TreeMedia {
    pub fn from_anime(a: &Anime) -> Self {
        TreeMedia {
            id: a.id,
            format: a.format,
            current_episode_count: match a.next_airing {
                Some(n) if n.episode > 0 => n.episode as i32 - 1,
                _ => a.episodes.map_or(-1, |n| n as i32),
            },
        }
    }
}

/// Result of walking a media tree over a lookup that may lack some nodes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaTreeWalk {
    /// Nodes found, in breadth-first order from the root.
    pub nodes: Vec<TreeMedia>,
    /// Related ids the lookup could not provide (fetch them, then walk again).
    pub missing: Vec<AnimeId>,
}

fn is_tree_edge(
    rel: RelationType,
    format: Option<MediaFormat>,
    status: Option<AiringStatus>,
) -> bool {
    matches!(rel, RelationType::Sequel | RelationType::Prequel)
        && status != Some(AiringStatus::NotYetReleased)
        && matches!(
            format,
            Some(
                MediaFormat::Tv
                    | MediaFormat::TvShort
                    | MediaFormat::Ona
                    | MediaFormat::Ova
                    | MediaFormat::Movie
                    | MediaFormat::Special
            )
        )
}

/// Seanime `FetchMediaTree`: the franchise chain reachable through prequel/sequel edges to
/// released TV/TV_SHORT/ONA/OVA/MOVIE/SPECIAL nodes (both directions, cycles broken).
pub fn walk_media_tree<'a>(
    root: &'a Anime,
    lookup: impl Fn(AnimeId) -> Option<&'a Anime>,
) -> MediaTreeWalk {
    let mut walk = MediaTreeWalk::default();
    let mut seen = HashSet::from([root.id]);
    let mut queue = VecDeque::from([root]);
    while let Some(a) = queue.pop_front() {
        walk.nodes.push(TreeMedia::from_anime(a));
        for r in &a.relations {
            if !is_tree_edge(r.relation_type, r.format, r.status) || !seen.insert(r.id) {
                continue;
            }
            match lookup(r.id) {
                Some(n) => queue.push_back(n),
                None => walk.missing.push(r.id),
            }
        }
    }
    walk
}

#[derive(Clone, Debug)]
struct Branch {
    id: AnimeId,
    min_part_abs: i64,
    max_part_abs: i64,
    min_abs: i64,
    max_abs: i64,
    total: i64,
    first_air_date: Option<String>,
}

/// Absolute-episode ranges of every media in a tree (Seanime `MediaTreeAnalysis`).
#[derive(Clone, Debug)]
pub struct MediaTreeAnalysis {
    branches: Vec<Branch>,
}

impl MediaTreeAnalysis {
    /// Build branches for the tree nodes that have a mapping with an episode 1. Returns `None`
    /// when no node qualifies.
    ///
    /// Branch order decides overlapping ranges (a one-episode OVA numbered 1 overlaps season 1).
    /// Seanime's order is random; here TV/TV_SHORT/ONA come first, then the other formats, each
    /// in first-episode air-date order, then by id.
    pub fn new(
        nodes: &[TreeMedia],
        mapping: impl Fn(AnimeId) -> Option<EpisodeMapping>,
    ) -> Option<Self> {
        let mut branches = Vec::new();
        let mut keys = Vec::new();
        for n in nodes {
            let Some(m) = mapping(n.id) else { continue };
            let Some(first) = m.first_episode.clone() else {
                continue;
            };
            let mut main_count = i64::from(m.main_episode_count);
            // AniDB lists a single episode (movie split into parts): trust AniList's count.
            if main_count == 1 && i64::from(n.current_episode_count) > main_count {
                main_count = i64::from(n.current_episode_count);
            }
            let (min_part_abs, max_part_abs) = m.part_range(main_count).unwrap_or((0, 0));
            let min_abs = i64::from(first.absolute_episode_number);
            let main_format = matches!(
                n.format,
                Some(MediaFormat::Tv | MediaFormat::TvShort | MediaFormat::Ona)
            );
            keys.push((
                !main_format,
                first.air_date.clone().unwrap_or_default(),
                n.id,
            ));
            branches.push(Branch {
                id: n.id,
                min_part_abs,
                max_part_abs,
                min_abs,
                max_abs: min_abs + main_count - 1,
                total: main_count,
                first_air_date: first.air_date,
            });
        }
        if branches.is_empty() {
            return None;
        }
        let mut order: Vec<usize> = (0..branches.len()).collect();
        order.sort_by(|&a, &b| {
            let (ka, kb) = (&keys[a], &keys[b]);
            // Undated branches sort after dated ones.
            (ka.0, ka.1.is_empty(), &ka.1, ka.2).cmp(&(kb.0, kb.1.is_empty(), &kb.1, kb.2))
        });
        let branches = order.into_iter().map(|i| branches[i].clone()).collect();
        Some(MediaTreeAnalysis { branches })
    }

    /// Relative episode number and owning media for an absolute episode number.
    ///
    /// Falls back to laying branches end to end in air-date order when no branch range
    /// contains `abs` (Seanime then also rewrites the branch ranges; here the analysis is left
    /// unchanged so results do not depend on call order).
    pub fn relative_episode(&self, abs: i32) -> Option<(i32, AnimeId)> {
        let abs = i64::from(abs);
        for b in &self.branches {
            if b.min_part_abs > 0
                && b.max_part_abs > 0
                && (b.min_part_abs..=b.max_part_abs).contains(&abs)
            {
                return Some(((abs - (b.min_part_abs - 1)) as i32, b.id));
            }
            // 0 = unknown absolute numbering: no range, leave it to the air-date fallback
            // (#245; `EpisodeMapping::offset` treats 0 the same way).
            if b.min_abs > 0 && (b.min_abs..=b.max_abs).contains(&abs) {
                return Some(((abs - (b.min_abs - 1)) as i32, b.id));
            }
        }

        let mut dated: Vec<(&str, &Branch)> = self
            .branches
            .iter()
            .filter_map(|b| {
                let d = b.first_air_date.as_deref()?;
                is_date_only(d).then_some((d, b))
            })
            .collect();
        dated.sort_by(|a, b| a.0.cmp(b.0));
        let mut min = 1;
        for (_, b) in dated {
            let max = min + b.total - 1;
            if (min..=max).contains(&abs) {
                return Some(((abs - (min - 1)) as i32, b.id));
            }
            min = max + 1;
        }
        None
    }
}

/// Go `time.Parse(time.DateOnly, s)` acceptance (strict `YYYY-MM-DD`, valid month/day).
fn is_date_only(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    // `b[4]`/`b[7]` are ASCII '-', so these byte ranges are char boundaries.
    let parse = |r: std::ops::Range<usize>| -> Option<u32> {
        let p = s.get(r)?;
        if p.bytes().all(|c| c.is_ascii_digit()) {
            p.parse().ok()
        } else {
            None
        }
    };
    let (Some(y), Some(m), Some(d)) = (parse(0..4), parse(5..7), parse(8..10)) else {
        return false;
    };
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&d)
}

/// How AniList's episode count relates to the mapping's (MATCH-19, Seanime `FindDiscrepancy`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Discrepancy {
    None,
    /// AniList counts an episode 0 that AniDB lists as special S1 (progress = episode + 1).
    AniListCountsEpisodeZero,
    /// AniList's count includes specials AniDB lists separately.
    AniListCountsSpecials,
    /// AniDB has more main episodes than AniList.
    AniDbHasMore,
}

/// Compare AniList's current episode count with the mapping's main episode count.
pub fn find_discrepancy(current_episode_count: i32, mapping: &EpisodeMapping) -> Discrepancy {
    let diff = i64::from(current_episode_count) - i64::from(mapping.main_episode_count);
    match diff {
        0 => Discrepancy::None,
        d if d < 0 => Discrepancy::AniDbHasMore,
        1 if mapping.has_special(1) => Discrepancy::AniListCountsEpisodeZero,
        d if d > 1 && mapping.has_special(1) && mapping.has_special(2) => {
            Discrepancy::AniListCountsSpecials
        }
        _ => Discrepancy::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapping(ep: u32, abs: u32, count: u32, date: &str) -> EpisodeMapping {
        EpisodeMapping {
            main_episode_count: count,
            first_episode: Some(FirstEpisode {
                episode_number: ep,
                absolute_episode_number: abs,
                air_date: Some(date.into()),
            }),
            specials: vec![],
        }
    }

    fn node(id: u32, cur: i32) -> TreeMedia {
        TreeMedia {
            id: AnimeId(id),
            format: Some(MediaFormat::Tv),
            current_episode_count: cur,
        }
    }

    #[test]
    fn absolute_ranges() {
        // 86: part 1 (11 eps, abs 1..11), part 2 (12 eps, abs 12..23)
        let nodes = [node(116589, 11), node(131586, 12)];
        let a = MediaTreeAnalysis::new(&nodes, |id| match id.0 {
            116589 => Some(mapping(1, 1, 11, "2021-04-11")),
            131586 => Some(mapping(12, 12, 12, "2021-10-03")),
            _ => None,
        })
        .unwrap();
        assert_eq!(a.relative_episode(23), Some((12, AnimeId(131586))));
        assert_eq!(a.relative_episode(20), Some((9, AnimeId(131586))));
        assert_eq!(a.relative_episode(3), Some((3, AnimeId(116589))));
    }

    #[test]
    fn part_relative_range_wins() {
        // Part 2 continuing a season at ep 12 with absolute 50: file "12" -> 1.
        let nodes = [node(2, 11)];
        let a =
            MediaTreeAnalysis::new(&nodes, |_| Some(mapping(12, 50, 11, "2023-01-05"))).unwrap();
        assert_eq!(a.relative_episode(12), Some((1, AnimeId(2))));
        assert_eq!(a.relative_episode(50), Some((1, AnimeId(2))));
    }

    #[test]
    fn date_fallback() {
        // No absolute numbers: lay branches end to end by air date.
        let nodes = [node(2, 12), node(1, 10)];
        let a = MediaTreeAnalysis::new(&nodes, |id| match id.0 {
            1 => Some(mapping(1, 0, 10, "2010-01-01")),
            2 => Some(mapping(1, 0, 12, "2012-01-01")),
            _ => None,
        })
        .unwrap();
        assert_eq!(a.relative_episode(14), Some((4, AnimeId(2))));
        assert_eq!(a.relative_episode(40), None);
    }

    #[test]
    fn unknown_absolute_is_not_a_range() {
        // #245: abs 0 must not make S2 cover 0..=11, so file 11 is S2 episode 1, not 12.
        let nodes = [node(1, 10), node(2, 12)];
        let a = MediaTreeAnalysis::new(&nodes, |id| match id.0 {
            1 => Some(mapping(1, 0, 10, "2010-01-01")),
            2 => Some(mapping(1, 0, 12, "2012-01-01")),
            _ => None,
        })
        .unwrap();
        assert_eq!(a.relative_episode(11), Some((1, AnimeId(2))));
        assert_eq!(a.relative_episode(10), Some((10, AnimeId(1))));
        assert_eq!(a.relative_episode(0), None);
        // A part continuing a season with unknown absolute numbering gets no part range.
        let a = MediaTreeAnalysis::new(&[node(3, 11)], |_| Some(mapping(12, 0, 11, "2023-01-05")))
            .unwrap();
        assert_eq!(a.relative_episode(12), None);
        assert_eq!(a.relative_episode(5), Some((5, AnimeId(3))));
    }

    #[test]
    fn dates() {
        assert!(is_date_only("2024-02-29"));
        assert!(!is_date_only("2023-02-29"));
        assert!(!is_date_only("2023-2-01"));
        assert!(!is_date_only(""));
    }

    #[test]
    fn discrepancies() {
        let mut m = EpisodeMapping {
            main_episode_count: 12,
            ..Default::default()
        };
        assert_eq!(find_discrepancy(12, &m), Discrepancy::None);
        assert_eq!(find_discrepancy(11, &m), Discrepancy::AniDbHasMore);
        assert_eq!(find_discrepancy(13, &m), Discrepancy::None);
        m.specials = vec![1];
        assert_eq!(
            find_discrepancy(13, &m),
            Discrepancy::AniListCountsEpisodeZero
        );
        assert_eq!(find_discrepancy(15, &m), Discrepancy::None);
        m.specials = vec![1, 2];
        assert_eq!(find_discrepancy(15, &m), Discrepancy::AniListCountsSpecials);
    }
}
