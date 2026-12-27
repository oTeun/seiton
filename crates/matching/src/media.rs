// Port of Seanime (https://github.com/5rahim/seanime), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Candidate media for matching (port of `library/anime/normalized_media.go` and the relation
//! flattening in `scanner/media_fetcher.go`).

use crate::comparison::{extract_season_number, value_contains_season};
use seiton_core::{AiringStatus, Anime, AnimeId, AnimeUserSettings, MediaFormat, RelationType};
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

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
    /// `now` (Unix seconds) says whether the cached next airing time has passed.
    pub fn from_anime(a: &Anime, user: Option<&AnimeUserSettings>, now: i64) -> Self {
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
            next_airing_episode: a.next_airing.filter(|n| n.episode > 0).map(|n| {
                let end = a.episodes.map_or(u32::MAX, |total| total.saturating_add(1));
                n.episode_at(now).min(end.max(n.episode))
            }),
        }
    }

    /// What decides which files this anime gets, as one number (#430). Without the airing state:
    /// that changes every week and only matters for new files.
    fn fingerprint(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.id.0.hash(&mut h);
        self.all_titles().for_each(|t| t.hash(&mut h));
        self.user_synonyms.hash(&mut h);
        self.format.map(|f| f as u8).hash(&mut h);
        (self.start_year, self.episodes).hash(&mut h);
        h.finish()
    }

    /// Changes when stored files may match differently: other candidates, titles, synonyms or
    /// episode counts. Not when only their order changes.
    pub fn fingerprint_all(media: &[MatchMedia]) -> u64 {
        media.iter().fold(media.len() as u64, |sum, m| {
            sum.wrapping_add(m.fingerprint())
        })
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

    /// An entry of its own for what a series entry has as extras: its files are its episodes.
    pub fn is_ova_or_special(&self) -> bool {
        matches!(
            self.format,
            Some(MediaFormat::Ova | MediaFormat::Ona | MediaFormat::Special)
        )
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

    /// #430: stored files are matched again for other titles, synonyms or anime, not for a new
    /// week of a running show or another order.
    #[test]
    fn the_fingerprint_follows_what_decides_a_match() {
        let show = |id: u32| MatchMedia {
            id: AnimeId(id),
            romaji: format!("Show {id}"),
            episodes: Some(12),
            ..Default::default()
        };
        let of = MatchMedia::fingerprint_all;
        let before = of(&[show(1), show(2)]);
        assert_eq!(before, of(&[show(2), show(1)]));
        let mut aired = show(2);
        (aired.next_airing_episode, aired.status) = (Some(5), Some(AiringStatus::Releasing));
        assert_eq!(before, of(&[show(1), aired]));
        let mut titled = show(2);
        titled.user_synonyms.push("Shou 2".into());
        assert_ne!(before, of(&[show(1), titled]));
        assert_ne!(before, of(&[show(1), show(2), show(3)]));
        assert_ne!(before, of(&[show(1)]));
    }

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

    /// #430: the cache still says "episode 5 airs next" when it is already out.
    #[test]
    fn an_episode_that_aired_counts() {
        let anime = Anime {
            episodes: Some(6),
            next_airing: Some(seiton_core::NextAiring {
                episode: 5,
                airing_at: 1_000_000,
            }),
            ..Default::default()
        };
        let count = |now| MatchMedia::from_anime(&anime, None, now).current_episode_count();
        assert_eq!(count(999_999), 4);
        assert_eq!(count(1_000_000), 5);
        assert_eq!(
            count(1_000_000 + 100 * 24 * 60 * 60),
            6,
            "never past the last"
        );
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
