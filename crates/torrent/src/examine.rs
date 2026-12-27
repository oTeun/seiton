//! Which anime and episode a release is (TOR-02, section 7.3). Pure.

use crate::lookup::unix_now;
use crate::model::{MediaId, ParsedRelease};
use seiton_core::{Anime, AnimeUserSettings, FuzzyDate};
use seiton_matching::{
    EpisodeData, Hydration, Hydrator, LocalFile, MatchMedia, Matcher, MediaContainer,
};
use std::collections::HashMap;
use std::sync::Mutex;

/// Anime types that are never episodes (7.3).
pub const INVALID_ANIME_TYPES: &[&str] = &[
    "OP", "ED", "NCOP", "NCED", "OPED", "OPENING", "ENDING", "PREVIEW", "PV", "CM", "SPOT", "LOGO",
    "MENU",
];
pub fn is_invalid_anime_type(t: &str) -> bool {
    INVALID_ANIME_TYPES
        .iter()
        .any(|x| x.eq_ignore_ascii_case(t.trim()))
}

/// Result of identifying a release (7.3).
#[derive(Clone, Debug, PartialEq)]
pub struct Identification {
    pub media_id: MediaId,
    /// Relative episode range after redirect (None for numberless batches).
    pub episode: Option<(u32, u32)>,
    pub confidence: f64,
    pub redirected: bool,
}

/// Identifies a parsed release against the user's anime (implemented with `seiton-matching`).
pub trait ReleaseIdentifier: Send + Sync {
    fn identify(&self, parsed: &ParsedRelease, title: &str) -> Option<Identification>;
}

/// [`ReleaseIdentifier`] over Seanime's matcher + hydrator with Taiga's validation.
pub struct MatchingIdentifier {
    container: MediaContainer,
    data: Box<dyn EpisodeData + Send + Sync>,
    start_dates: HashMap<MediaId, FuzzyDate>,
    today_days: i64,
    cache: Mutex<HashMap<String, Option<Identification>>>,
}

const CACHE_CAP: usize = 4096;
const MAX_CANDIDATES: usize = 3;

impl MatchingIdentifier {
    /// `pool` in priority order (list first, then cached airing anime, then relations).
    pub fn new(
        pool: &[(Anime, Option<AnimeUserSettings>)],
        data: Box<dyn EpisodeData + Send + Sync>,
        today: FuzzyDate,
    ) -> Self {
        let now = unix_now();
        let container = MediaContainer::new(
            pool.iter()
                .map(|(a, u)| MatchMedia::from_anime(a, u.as_ref(), now)),
        );
        MatchingIdentifier {
            container,
            data,
            start_dates: pool.iter().map(|(a, _)| (a.id, a.start_date)).collect(),
            today_days: today.to_days().unwrap_or(i64::MAX / 2),
            cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn len(&self) -> usize {
        self.container.len()
    }
    pub fn is_empty(&self) -> bool {
        self.container.is_empty()
    }

    fn not_aired(&self, id: MediaId) -> bool {
        let Some(d) = self.start_dates.get(&id) else {
            return false;
        };
        if d.year == 0 {
            return false;
        }
        let full = FuzzyDate::new(d.year, d.month.max(1), d.day.max(1));
        full.to_days()
            .is_some_and(|days| days > self.today_days + 1)
    }

    fn validate(
        &self,
        parsed: &ParsedRelease,
        lf: &LocalFile,
        media: &MatchMedia,
    ) -> Option<Identification> {
        if self.not_aired(media.id) {
            return None;
        }
        let ok = |episode, redirected| {
            Some(Identification {
                media_id: media.id,
                episode,
                confidence: 0.0,
                redirected,
            })
        };
        if parsed.episode_numbers.is_empty() {
            if media.episodes == Some(1) {
                return ok(Some((1, 1)), false);
            }
            if parsed.file_extension.is_empty() || media.episodes.is_none() {
                return ok(None, false);
            }
            return None;
        }
        let (low, high) = parsed.episode_range();
        if high == 0 {
            return ok(Some((0, 0)), false);
        }
        match media.episodes {
            None => return ok(Some((low, high)), false),
            Some(c) if c == 0 || high <= c => return ok(Some((low, high)), false),
            _ => {}
        }
        // allow_sequels: absolute -> relative through the mapping / media tree.
        let mut f = lf.clone();
        f.parsed.episode = high.to_string();
        f.parsed.episode_range.clear();
        f.media_id = Some(media.id);
        let h = Hydrator::new(&self.container, self.data.as_ref()).hydrate_file(&mut f);
        if h != Hydration::Normalized || f.metadata.episode < 1 {
            return None;
        }
        let rel = f.metadata.episode as u32;
        let offset = high - rel;
        let low_rel = if low > offset { low - offset } else { rel };
        Some(Identification {
            media_id: f.media_id.unwrap_or(media.id),
            episode: Some((low_rel.min(rel), rel)),
            confidence: 0.0,
            redirected: true,
        })
    }

    fn identify_uncached(&self, parsed: &ParsedRelease, title: &str) -> Option<Identification> {
        if self.container.is_empty() || parsed.anime_type.iter().any(|t| is_invalid_anime_type(t)) {
            return None;
        }
        let lf = LocalFile::from_parts(title, title, &[] as &[&str]);
        if lf.is_probably_nc() {
            return None;
        }
        let matcher = Matcher::new(&self.container);
        let mut excluded = Vec::new();
        for _ in 0..MAX_CANDIDATES {
            let outcome = matcher.match_file_excluding(&lf, &excluded);
            let id = outcome.media_id?;
            let media = self.container.get(id)?;
            if let Some(mut ident) = self.validate(parsed, &lf, media) {
                ident.confidence = outcome.score;
                return Some(ident);
            }
            excluded.push(id);
        }
        None
    }
}

impl ReleaseIdentifier for MatchingIdentifier {
    fn identify(&self, parsed: &ParsedRelease, title: &str) -> Option<Identification> {
        if let Ok(c) = self.cache.lock()
            && let Some(hit) = c.get(title)
        {
            return hit.clone();
        }
        let r = self.identify_uncached(parsed, title);
        if let Ok(mut c) = self.cache.lock() {
            if c.len() >= CACHE_CAP {
                c.clear();
            }
            c.insert(title.to_string(), r.clone());
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_identifier() {
        use seiton_core::{AnimeId, MediaFormat, Titles};
        use seiton_matching::{EpisodeMapping, FirstEpisode, NoEpisodeData, TreeMedia};
        let anime = |id: u32, romaji: &str, eps: Option<u32>, start: FuzzyDate| Anime {
            id: AnimeId(id),
            titles: Titles {
                romaji: romaji.into(),
                ..Default::default()
            },
            episodes: eps,
            format: Some(MediaFormat::Tv),
            start_date: start,
            ..Default::default()
        };
        let today = FuzzyDate::new(2024, 6, 1);
        let mut s1 = anime(150672, "Oshi no Ko", Some(11), FuzzyDate::new(2023, 4, 12));
        let mut s2 = anime(
            166531,
            "Oshi no Ko 2nd Season",
            Some(13),
            FuzzyDate::new(2024, 7, 3),
        );
        s1.relations.push(seiton_core::Relation {
            relation_type: seiton_core::RelationType::Sequel,
            id: s2.id,
            format: Some(MediaFormat::Tv),
            status: Some(seiton_core::AiringStatus::Finished),
            title: String::new(),
        });
        s2.relations.push(seiton_core::Relation {
            relation_type: seiton_core::RelationType::Prequel,
            id: s1.id,
            format: Some(MediaFormat::Tv),
            status: Some(seiton_core::AiringStatus::Finished),
            title: String::new(),
        });
        let frieren = anime(
            154587,
            "Sousou no Frieren",
            Some(28),
            FuzzyDate::new(2023, 9, 29),
        );
        let future = anime(999, "Future Show", Some(12), FuzzyDate::new(2030, 1, 1));
        let pool: Vec<(Anime, Option<AnimeUserSettings>)> =
            [frieren.clone(), s1.clone(), future.clone()]
                .into_iter()
                .map(|a| (a, None))
                .collect();
        let id = MatchingIdentifier::new(&pool, Box::new(NoEpisodeData), today);
        let ident = |t: &str| id.identify(&ParsedRelease::parse(t), t);
        let r = ident("[SubsPlease] Sousou no Frieren - 12 (1080p) [ABCD1234].mkv").unwrap();
        assert_eq!((r.media_id, r.episode), (AnimeId(154587), Some((12, 12))));
        assert!(ident("[Group] Completely Different Thing - 01").is_none());
        assert!(ident("[Group] Future Show - 01 (1080p)").is_none());
        assert!(ident("[SubsPlease] Sousou no Frieren - 30 (1080p)").is_none());
        assert!(ident("[Group] Sousou no Frieren - NCOP1 (1080p).mkv").is_none());

        // Absolute redirect through the media tree: "Oshi no Ko - 16" -> S2 ep 5 (11 + 5).
        struct Data(Vec<Anime>);
        impl EpisodeData for Data {
            fn mapping(&self, id: AnimeId) -> Option<EpisodeMapping> {
                let (first, abs, count) = if id.0 == 150672 {
                    (1, 1, 11)
                } else {
                    (1, 12, 13)
                };
                Some(EpisodeMapping {
                    main_episode_count: count,
                    first_episode: Some(FirstEpisode {
                        episode_number: first,
                        absolute_episode_number: abs,
                        air_date: None,
                    }),
                    specials: vec![],
                })
            }
            fn media_tree(&self, id: AnimeId) -> Option<Vec<TreeMedia>> {
                let root = self.0.iter().find(|a| a.id == id)?;
                Some(
                    seiton_matching::walk_media_tree(root, |i| self.0.iter().find(|a| a.id == i))
                        .nodes,
                )
            }
        }
        let s2_aired = Anime {
            start_date: FuzzyDate::new(2024, 5, 1),
            ..s2.clone()
        };
        let pool: Vec<(Anime, Option<AnimeUserSettings>)> =
            vec![(s1.clone(), None), (s2_aired.clone(), None)];
        let id = MatchingIdentifier::new(&pool, Box::new(Data(vec![s1, s2_aired])), today);
        let t = "[SubsPlease] Oshi no Ko - 16 (1080p)";
        let r = id.identify(&ParsedRelease::parse(t), t).unwrap();
        assert_eq!(
            (r.media_id, r.episode, r.redirected),
            (AnimeId(166531), Some((5, 5)), true)
        );
    }
}
