// Port of Seanime (https://github.com/5rahim/seanime), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Candidate media for matching (port of `library/anime/normalized_media.go` and the relation
//! flattening in `scanner/media_fetcher.go`).

use crate::comparison::{extract_season_number, value_contains_season};
use seiton_core::{AiringStatus, Anime, AnimeId, AnimeUserSettings, MediaFormat, RelationType};
use std::collections::HashSet;

/// The subset of AniList media data the matcher and hydrator read (Seanime `NormalizedMedia`).
/// Empty title strings mean "absent".
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MatchMedia {
    pub id: AnimeId,
    pub romaji: String,
    pub english: String,
    pub native: String,
    pub user_preferred: String,
    pub synonyms: Vec<String>,
    /// The user's recognition synonyms (MATCH-11): matched before any scoring.
    pub user_synonyms: Vec<String>,
    pub format: Option<MediaFormat>,
    pub status: Option<AiringStatus>,
    /// Start date year (0 = unknown).
    pub start_year: u16,
    pub episodes: Option<u32>,
    /// Episode number of the next airing episode, if one is scheduled.
    pub next_airing_episode: Option<u32>,
}

impl MatchMedia {
    pub fn from_anime(a: &Anime, user: Option<&AnimeUserSettings>) -> Self {
        MatchMedia {
            id: a.id,
            romaji: a.titles.romaji.clone(),
            english: a.titles.english.clone(),
            native: a.titles.native.clone(),
            user_preferred: a.titles.user_preferred.clone(),
            synonyms: a.synonyms.clone(),
            user_synonyms: user
                .map(|u| {
                    u.synonyms
                        .iter()
                        .filter(|s| !s.trim().is_empty())
                        .cloned()
                        .collect()
                })
                .unwrap_or_default(),
            format: a.format,
            status: a.status,
            start_year: a.start_date.year,
            episodes: a.episodes,
            next_airing_episode: a.next_airing.map(|n| n.episode),
        }
    }

    /// userPreferred > english > romaji > native.
    pub fn title_safe(&self) -> &str {
        [
            &self.user_preferred,
            &self.english,
            &self.romaji,
            &self.native,
        ]
        .into_iter()
        .find(|t| !t.is_empty())
        .map_or("", String::as_str)
    }

    /// Romaji, english, native, userPreferred, then synonyms (non-empty only).
    pub fn all_titles(&self) -> impl Iterator<Item = &str> {
        [
            &self.romaji,
            &self.english,
            &self.native,
            &self.user_preferred,
        ]
        .into_iter()
        .chain(&self.synonyms)
        .map(String::as_str)
        .filter(|t| !t.is_empty())
    }

    /// Seanime `GetPossibleSeasonNumber`: highest season number among season-like synonyms and
    /// the English/romaji titles; -1 when there are no synonyms or no season.
    pub fn possible_season_number(&self) -> i32 {
        if self.synonyms.is_empty() {
            return -1;
        }
        self.synonyms
            .iter()
            .filter(|s| value_contains_season(s))
            .chain(
                [&self.english, &self.romaji]
                    .into_iter()
                    .filter(|t| !t.is_empty()),
            )
            .map(|t| extract_season_number(t))
            .max()
            .unwrap_or(-1)
    }

    /// Seanime `GetCurrentEpisodeCount`: aired episodes for airing shows (next airing - 1), else
    /// the total, else -1.
    pub fn current_episode_count(&self) -> i32 {
        match self.next_airing_episode {
            Some(n) if n > 0 => (n - 1) as i32,
            _ => self.total_episode_count(),
        }
    }

    /// Total episodes or -1 when unknown.
    pub fn total_episode_count(&self) -> i32 {
        self.episodes.map_or(-1, |n| n as i32)
    }

    pub fn is_movie(&self) -> bool {
        self.format == Some(MediaFormat::Movie)
    }
}

/// Relation edges followed when building the candidate set: prequel, sequel, spin-off,
/// alternative and parent nodes that are TV, movies, OVAs or specials.
pub fn is_candidate_relation(rel: RelationType, format: Option<MediaFormat>) -> bool {
    matches!(
        rel,
        RelationType::Prequel
            | RelationType::Sequel
            | RelationType::SpinOff
            | RelationType::Alternative
            | RelationType::Parent
    ) && matches!(
        format,
        Some(MediaFormat::Movie | MediaFormat::Ova | MediaFormat::Special | MediaFormat::Tv)
    )
}

/// Ids of the candidate set for matching (MATCH-05): the collection in order, then the one-hop
/// relations accepted by [`is_candidate_relation`], deduplicated. The caller loads each id from
/// its cache (relation nodes may need fetching before they can be matched).
pub fn candidate_ids<'a>(collection: impl IntoIterator<Item = &'a Anime>) -> Vec<AnimeId> {
    let collection: Vec<&Anime> = collection.into_iter().collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for a in &collection {
        if seen.insert(a.id) {
            out.push(a.id);
        }
    }
    for a in &collection {
        for r in &a.relations {
            if is_candidate_relation(r.relation_type, r.format) && seen.insert(r.id) {
                out.push(r.id);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn episode_counts() {
        let mut m = MatchMedia {
            episodes: Some(12),
            ..Default::default()
        };
        assert_eq!(m.current_episode_count(), 12);
        m.next_airing_episode = Some(5);
        assert_eq!(m.current_episode_count(), 4);
        assert_eq!(m.total_episode_count(), 12);
        m.episodes = None;
        assert_eq!(m.total_episode_count(), -1);
        m.next_airing_episode = None;
        assert_eq!(m.current_episode_count(), -1);
    }

    #[test]
    fn possible_season() {
        let m = MatchMedia {
            romaji: "Jujutsu Kaisen 2nd Season".into(),
            english: "JUJUTSU KAISEN Season 2".into(),
            synonyms: vec!["JJK S2".into()],
            ..Default::default()
        };
        assert_eq!(m.possible_season_number(), 2);
        let no_syn = MatchMedia {
            romaji: "Jujutsu Kaisen 2nd Season".into(),
            ..Default::default()
        };
        assert_eq!(no_syn.possible_season_number(), -1);
    }
}
