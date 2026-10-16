//! Season review (SEAS-02/05, Taiga v1 `SeasonDatabase::Review`): which anime belong on the
//! Seasons page. NSFW titles and titles whose start date lies outside the season are dropped,
//! and cached anime that start in the season (list entries, earlier searches) are added.

use crate::anime::Anime;
use crate::ids::AnimeId;
use crate::season::Season;
use std::collections::HashSet;

/// Taiga `kMaxMissingItems`: a season needs a refresh when more items than this lack a start
/// date or a synopsis.
pub const SEASON_MAX_MISSING: usize = 20;

/// Whether `anime` belongs in `season`: a start date with a month decides; otherwise
/// AniList's own season fields must match.
pub fn in_season(season: Season, anime: &Anime) -> bool {
    match season.contains(&anime.start_date) {
        Some(inside) => inside,
        None => anime.season == season.name && anime.season_year == Some(season.year),
    }
}

/// Taiga's season review: dedupe, drop NSFW (`hide_nsfw`), drop titles outside the season,
/// then add `local` anime (the cache) that belong to it. Order is kept.
pub fn review_season(
    season: Season,
    fetched: Vec<Anime>,
    local: Vec<Anime>,
    hide_nsfw: bool,
) -> Vec<Anime> {
    let mut seen: HashSet<AnimeId> = HashSet::new();
    fetched
        .into_iter()
        .chain(local)
        .filter(|a| seen.insert(a.id))
        .filter(|a| !(hide_nsfw && a.is_nsfw()))
        .filter(|a| in_season(season, a))
        .collect()
}

/// Taiga `IsRefreshRequired`: more than [`SEASON_MAX_MISSING`] items lack a start date or a
/// synopsis.
pub fn season_needs_refresh(anime: &[Anime]) -> bool {
    anime
        .iter()
        .filter(|a| a.start_date.year == 0 || a.description.is_empty())
        .count()
        > SEASON_MAX_MISSING
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::date::FuzzyDate;
    use crate::season::SeasonName;

    fn anime(id: u32, start: FuzzyDate, season: Option<(SeasonName, u16)>) -> Anime {
        let mut a = Anime::new(AnimeId(id));
        a.start_date = start;
        if let Some((n, y)) = season {
            a.season = Some(n);
            a.season_year = Some(y);
        }
        a
    }

    fn ids(v: &[Anime]) -> Vec<u32> {
        v.iter().map(|a| a.id.0).collect()
    }

    #[test]
    fn review_drops_nsfw_out_of_range_and_duplicates() {
        let winter = Season::new(SeasonName::Winter, 2024);
        let w = Some((SeasonName::Winter, 2024));
        let mut adult = anime(3, FuzzyDate::new(2024, 1, 5), w);
        adult.is_adult = true;
        let mut hentai = anime(4, FuzzyDate::new(2024, 1, 5), w);
        hentai.genres = vec!["Hentai".into()];
        let fetched = vec![
            anime(1, FuzzyDate::new(2023, 12, 28), w), // December counts as Winter
            anime(2, FuzzyDate::new(2024, 4, 1), w),   // listed, but starts in Spring
            adult,
            hentai,
            anime(5, FuzzyDate::EMPTY, w), // no date: trust AniList
            anime(6, FuzzyDate::new(2024, 0, 0), w), // year only: trust AniList
            anime(1, FuzzyDate::new(2023, 12, 28), w), // duplicate
            anime(7, FuzzyDate::EMPTY, None), // nothing known
            anime(8, FuzzyDate::new(2024, 0, 0), None), // year only, no season
        ];
        let local = vec![
            anime(9, FuzzyDate::new(2024, 2, 10), None), // cached list item in range
            anime(10, FuzzyDate::new(2024, 3, 10), None), // Spring
            anime(5, FuzzyDate::EMPTY, w),               // already there
        ];
        let reviewed = review_season(winter, fetched.clone(), local, true);
        assert_eq!(ids(&reviewed), vec![1, 5, 6, 9]);
        let with_nsfw = review_season(winter, fetched, Vec::new(), false);
        assert_eq!(ids(&with_nsfw), vec![1, 3, 4, 5, 6]);
    }

    #[test]
    fn dedupe_keeps_the_first_copy() {
        let fall = Season::new(SeasonName::Fall, 2024);
        let mut first = anime(1, FuzzyDate::new(2024, 10, 3), None);
        first.description = "fetched".into();
        let mut local = first.clone();
        local.description = "cached".into();
        let reviewed = review_season(fall, vec![first], vec![local], true);
        assert_eq!(reviewed.len(), 1);
        assert_eq!(reviewed[0].description, "fetched");
        // A duplicate that is dropped (outside the season) does not hide a later copy either:
        // the first copy decides.
        let out = anime(2, FuzzyDate::new(2024, 6, 1), None);
        let inside = anime(2, FuzzyDate::new(2024, 10, 1), None);
        assert!(review_season(fall, vec![out], vec![inside], true).is_empty());
    }

    #[test]
    fn in_season_prefers_the_start_date() {
        let spring = Season::new(SeasonName::Spring, 2024);
        let s = Some((SeasonName::Spring, 2024));
        assert!(in_season(
            spring,
            &anime(1, FuzzyDate::new(2024, 4, 6), None)
        ));
        assert!(!in_season(spring, &anime(1, FuzzyDate::new(2024, 6, 1), s)));
        assert!(in_season(spring, &anime(1, FuzzyDate::EMPTY, s)));
        assert!(!in_season(
            spring,
            &anime(1, FuzzyDate::EMPTY, Some((SeasonName::Spring, 2023)))
        ));
        assert!(!in_season(spring, &anime(1, FuzzyDate::EMPTY, None)));
    }

    #[test]
    fn refresh_needed_when_many_items_lack_data() {
        let complete = |id| {
            let mut a = anime(id, FuzzyDate::new(2024, 10, 1), None);
            a.description = "x".into();
            a
        };
        let mut v: Vec<Anime> = (0..30).map(complete).collect();
        assert!(!season_needs_refresh(&v));
        for a in v.iter_mut().take(SEASON_MAX_MISSING) {
            a.description.clear();
        }
        assert!(!season_needs_refresh(&v));
        v[25].start_date = FuzzyDate::EMPTY;
        assert!(season_needs_refresh(&v));
        assert!(!season_needs_refresh(&[]));
    }
}
