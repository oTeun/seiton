//! Episode list of the anime page (issue #2): how many episodes to show and whether each has
//! aired.

use crate::MAX_EPISODE_COUNT;
use crate::anime::Anime;
use crate::date::FuzzyDate;
use crate::enums::AiringStatus;

/// Whether an episode has aired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Airing {
    Aired,
    /// Not aired yet; `at` (unix seconds) is known for the next episode only.
    Upcoming {
        at: Option<i64>,
    },
    Unknown,
}

/// Episodes to list: the total when AniList knows it, else the highest episode anything
/// knows of (next airing, progress, mapping, library), capped at [`MAX_EPISODE_COUNT`].
pub fn episode_count(anime: &Anime, progress: u32, known: u32) -> u32 {
    let n = anime.total_episodes().unwrap_or_else(|| {
        let next = anime.next_airing.map_or(0, |a| a.episode);
        next.max(progress).max(known)
    });
    n.min(MAX_EPISODE_COUNT)
}

/// Whether episode `n` has aired. The next airing episode decides when known, then the
/// airing status, then the episode's air date (from the mapping) against `today`.
pub fn airing(anime: &Anime, n: u32, air_date: Option<FuzzyDate>, today: FuzzyDate) -> Airing {
    if let Some(next) = anime.next_airing {
        return match n.cmp(&next.episode) {
            std::cmp::Ordering::Less => Airing::Aired,
            std::cmp::Ordering::Equal => Airing::Upcoming {
                at: Some(next.airing_at),
            },
            std::cmp::Ordering::Greater => Airing::Upcoming { at: None },
        };
    }
    match anime.status {
        Some(AiringStatus::Finished) => return Airing::Aired,
        Some(AiringStatus::NotYetReleased) => return Airing::Upcoming { at: None },
        _ => {}
    }
    match air_date.filter(FuzzyDate::is_complete) {
        Some(d) if d <= today => Airing::Aired,
        Some(_) => Airing::Upcoming { at: None },
        None => Airing::Unknown,
    }
}

/// Split `count` episodes into pages of `size` as `(first, last)`, for the episode range tabs.
pub fn episode_pages(count: u32, size: u32) -> Vec<(u32, u32)> {
    let size = size.max(1);
    (0..count.div_ceil(size))
        .map(|i| (i * size + 1, ((i + 1) * size).min(count)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anime::NextAiring;
    use crate::ids::AnimeId;

    fn airing_show() -> Anime {
        let mut a = Anime::new(AnimeId(1));
        a.status = Some(AiringStatus::Releasing);
        a.next_airing = Some(NextAiring {
            episode: 5,
            airing_at: 1_000,
        });
        a
    }

    #[test]
    fn count_prefers_the_total_and_otherwise_the_highest_known() {
        let mut a = airing_show();
        assert_eq!(episode_count(&a, 2, 0), 5);
        assert_eq!(episode_count(&a, 7, 9), 9);
        a.episodes = Some(12);
        assert_eq!(episode_count(&a, 2, 30), 12);
        a.episodes = None;
        a.next_airing = None;
        assert_eq!(episode_count(&a, 100_000, 0), MAX_EPISODE_COUNT);
    }

    #[test]
    fn next_airing_decides_first() {
        let a = airing_show();
        let today = FuzzyDate::new(2024, 1, 1);
        assert_eq!(airing(&a, 4, None, today), Airing::Aired);
        assert_eq!(
            airing(&a, 5, None, today),
            Airing::Upcoming { at: Some(1_000) }
        );
        assert_eq!(airing(&a, 6, None, today), Airing::Upcoming { at: None });
    }

    #[test]
    fn status_then_air_date() {
        let today = FuzzyDate::new(2024, 5, 10);
        let mut a = Anime::new(AnimeId(1));
        a.status = Some(AiringStatus::Finished);
        assert_eq!(airing(&a, 99, None, today), Airing::Aired);
        a.status = Some(AiringStatus::NotYetReleased);
        assert_eq!(airing(&a, 1, None, today), Airing::Upcoming { at: None });
        a.status = Some(AiringStatus::Releasing);
        let past = Some(FuzzyDate::new(2024, 5, 10));
        let future = Some(FuzzyDate::new(2024, 5, 11));
        assert_eq!(airing(&a, 1, past, today), Airing::Aired);
        assert_eq!(airing(&a, 2, future, today), Airing::Upcoming { at: None });
        assert_eq!(airing(&a, 3, None, today), Airing::Unknown);
        let partial = Some(FuzzyDate::new(2024, 5, 0));
        assert_eq!(airing(&a, 3, partial, today), Airing::Unknown);
    }

    #[test]
    fn pages_cover_every_episode() {
        assert_eq!(episode_pages(0, 100), vec![]);
        assert_eq!(episode_pages(12, 100), vec![(1, 12)]);
        assert_eq!(
            episode_pages(250, 100),
            vec![(1, 100), (101, 200), (201, 250)]
        );
    }
}
