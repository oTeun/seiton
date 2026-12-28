//! Anime metadata and per-anime user settings, with Taiga-semantics derived helpers.

use crate::MAX_EPISODE_COUNT;
use crate::date::FuzzyDate;
use crate::enums::{AgeRating, AiringStatus, ListStatus, MediaFormat, RelationType, TitleLanguage};
use crate::ids::AnimeId;
use crate::season::{Season, SeasonName};
use serde::{Deserialize, Serialize};

const HOUR: i64 = 3600;
const WEEK: i64 = 7 * 24 * HOUR;

/// Empty string means "not available".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Titles {
    #[serde(default)]
    pub romaji: String,
    #[serde(default)]
    pub english: String,
    #[serde(default)]
    pub native: String,
    #[serde(default)]
    pub user_preferred: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tag {
    pub name: String,
    #[serde(default)]
    pub is_spoiler: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trailer {
    pub id: String,
    /// e.g. "youtube".
    pub site: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextAiring {
    pub episode: u32,
    /// Unix seconds.
    pub airing_at: i64,
}

impl NextAiring {
    /// The episode that airs next at `now`. This is a cached answer: once its time has passed
    /// that episode is out, and one more for every week since.
    pub fn episode_at(&self, now: i64) -> u32 {
        const WEEK: i64 = 7 * 24 * 60 * 60;
        if self.airing_at <= 0 || now < self.airing_at {
            return self.episode;
        }
        let weeks = u32::try_from((now - self.airing_at) / WEEK).unwrap_or(u32::MAX);
        self.episode.saturating_add(weeks).saturating_add(1)
    }
}

/// Edge to a related media node (enough for tree walks without fetching the node).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relation {
    pub relation_type: RelationType,
    pub id: AnimeId,
    #[serde(default)]
    pub format: Option<MediaFormat>,
    #[serde(default)]
    pub status: Option<AiringStatus>,
    /// AniList's preferred title of the related anime (empty in caches from before it was
    /// fetched).
    #[serde(default)]
    pub title: String,
}

/// Anime metadata as cached from AniList.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Anime {
    pub id: AnimeId,
    #[serde(default)]
    pub id_mal: Option<u32>,
    #[serde(default)]
    pub titles: Titles,
    #[serde(default)]
    pub synonyms: Vec<String>,
    #[serde(default)]
    pub format: Option<MediaFormat>,
    #[serde(default)]
    pub status: Option<AiringStatus>,
    /// Total episodes; `None` when unknown.
    #[serde(default)]
    pub episodes: Option<u32>,
    /// Minutes per episode.
    #[serde(default)]
    pub duration: Option<u32>,
    #[serde(default)]
    pub season: Option<SeasonName>,
    #[serde(default)]
    pub season_year: Option<u16>,
    #[serde(default)]
    pub start_date: FuzzyDate,
    #[serde(default)]
    pub end_date: FuzzyDate,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub tags: Vec<Tag>,
    /// Main studios.
    #[serde(default)]
    pub studios: Vec<String>,
    /// Non-main studios.
    #[serde(default)]
    pub producers: Vec<String>,
    /// Raw AniList description (HTML).
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub banner_url: Option<String>,
    /// Mean score 0-100.
    #[serde(default)]
    pub mean_score: Option<u8>,
    /// Weighted average score 0-100.
    #[serde(default)]
    pub average_score: Option<u8>,
    #[serde(default)]
    pub popularity: Option<u32>,
    #[serde(default)]
    pub is_adult: bool,
    #[serde(default)]
    pub country_of_origin: Option<String>,
    #[serde(default)]
    pub trailer: Option<Trailer>,
    #[serde(default)]
    pub next_airing: Option<NextAiring>,
    #[serde(default)]
    pub relations: Vec<Relation>,
    #[serde(default)]
    pub site_url: Option<String>,
    /// Unix seconds of the last metadata fetch (0 = never).
    #[serde(default)]
    pub fetched_at: i64,
}

/// Per-anime local user settings (never synced).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimeUserSettings {
    /// Overrides every title preference when non-empty.
    #[serde(default)]
    pub display_title: String,
    #[serde(default)]
    pub synonyms: Vec<String>,
    /// Anime folder (path as text).
    #[serde(default)]
    pub folder: String,
}

fn first_nonempty<'a>(candidates: &[&'a str]) -> &'a str {
    candidates
        .iter()
        .copied()
        .find(|s| !s.is_empty())
        .unwrap_or("")
}

impl Anime {
    pub fn new(id: AnimeId) -> Self {
        Self {
            id,
            ..Self::default()
        }
    }

    // ---- titles -------------------------------------------------------------------------

    /// Title per language preference. Taiga returns romaji/english/native with romaji as the
    /// fallback; we extend the chain so a value is returned whenever *any* title exists.
    pub fn preferred_title<'a>(
        &'a self,
        lang: TitleLanguage,
        settings: Option<&'a AnimeUserSettings>,
    ) -> &'a str {
        if let Some(s) = settings.filter(|s| !s.display_title.is_empty()) {
            return &s.display_title;
        }
        let t = &self.titles;
        match lang {
            TitleLanguage::Romaji => {
                first_nonempty(&[&t.romaji, &t.user_preferred, &t.english, &t.native])
            }
            TitleLanguage::English => {
                first_nonempty(&[&t.english, &t.romaji, &t.user_preferred, &t.native])
            }
            TitleLanguage::Native => {
                first_nonempty(&[&t.native, &t.romaji, &t.user_preferred, &t.english])
            }
        }
    }

    /// Seanime `GetTitleSafe`: userPreferred > english > romaji > native.
    pub fn title_safe(&self) -> &str {
        let t = &self.titles;
        first_nonempty(&[&t.user_preferred, &t.english, &t.romaji, &t.native])
    }

    /// Every non-empty title for matching, in Seanime order: romaji, english, native,
    /// userPreferred, then AniList synonyms.
    pub fn all_titles(&self) -> impl Iterator<Item = &str> {
        let t = &self.titles;
        [&t.romaji, &t.english, &t.native, &t.user_preferred]
            .into_iter()
            .map(String::as_str)
            .chain(self.synonyms.iter().map(String::as_str))
            .filter(|s| !s.is_empty())
    }

    /// [`all_titles`](Self::all_titles) plus the user's synonyms and display-title override.
    pub fn all_titles_with_user<'a>(
        &'a self,
        settings: Option<&'a AnimeUserSettings>,
    ) -> impl Iterator<Item = &'a str> {
        let extra = settings.into_iter().flat_map(|s| {
            std::iter::once(s.display_title.as_str()).chain(s.synonyms.iter().map(String::as_str))
        });
        self.all_titles().chain(extra.filter(|s| !s.is_empty()))
    }

    // ---- classification -----------------------------------------------------------------

    pub fn age_rating(&self) -> AgeRating {
        AgeRating::from_is_adult(self.is_adult)
    }

    /// Taiga `isNsfw`: adult flag, or (rating unknown and) a "Hentai" genre.
    pub fn is_nsfw(&self) -> bool {
        self.is_adult || self.genres.iter().any(|g| g == "Hentai")
    }

    pub fn is_tv(&self) -> bool {
        self.format.is_some_and(MediaFormat::is_tv)
    }

    /// Season derived from stored season/year, falling back to the start date.
    pub fn season_info(&self) -> Season {
        if self.season.is_some() || self.season_year.is_some() {
            Season {
                name: self.season,
                year: self.season_year.unwrap_or(0),
            }
        } else {
            Season::from_date(&self.start_date)
        }
    }

    /// Tags without spoilers (SYNC-05 excludes them from display).
    pub fn visible_tags(&self) -> impl Iterator<Item = &Tag> {
        self.tags.iter().filter(|t| !t.is_spoiler)
    }

    /// YouTube trailer id (only when the site is YouTube).
    pub fn youtube_trailer_id(&self) -> Option<&str> {
        self.trailer
            .as_ref()
            .filter(|t| t.site.eq_ignore_ascii_case("youtube"))
            .map(|t| t.id.as_str())
    }

    /// Page of the trailer on its site (YouTube or Dailymotion, the sites AniList uses).
    pub fn trailer_url(&self) -> Option<String> {
        let t = self.trailer.as_ref().filter(|t| !t.id.is_empty())?;
        let id = crate::links::url_encode(&t.id);
        match t.site.to_ascii_lowercase().as_str() {
            "youtube" => Some(format!("https://www.youtube.com/watch?v={id}")),
            "dailymotion" => Some(format!("https://www.dailymotion.com/video/{id}")),
            _ => None,
        }
    }

    pub fn url(&self) -> String {
        self.site_url
            .clone()
            .unwrap_or_else(|| self.id.anilist_url())
    }

    // ---- episode counts -----------------------------------------------------------------

    /// Total episode count if known and > 0.
    pub fn total_episodes(&self) -> Option<u32> {
        self.episodes.filter(|&n| n > 0)
    }

    /// Total, or `-1` when unknown (Taiga convention).
    pub fn total_episodes_or_unknown(&self) -> i32 {
        self.total_episodes().map_or(-1, |n| n as i32)
    }

    /// Seanime `GetCurrentEpisodeCount`: `next_airing.episode - 1` overrides the total when a next
    /// airing episode is known; otherwise the total.
    pub fn current_episode_count(&self) -> Option<u32> {
        match self.next_airing {
            Some(n) if n.episode > 0 => Some(n.episode - 1),
            _ => self.total_episodes(),
        }
    }

    /// Taiga `estimateEpisodeCount`: known count, else a guess from the last known episode
    /// (0 = cannot estimate).
    pub fn estimate_episode_count(&self, last_known_episode: u32) -> u32 {
        if let Some(n) = self.total_episodes() {
            return n;
        }
        match last_known_episode {
            0..=11 => 12,
            12..=23 => 26,
            24..=49 => 52,
            _ => 0,
        }
    }

    /// Taiga `estimateEpisodeLength` in minutes.
    pub fn estimate_episode_length(&self) -> u32 {
        if let Some(d) = self.duration.filter(|&d| d > 0) {
            return d;
        }
        match self.format {
            Some(MediaFormat::Movie) => 90,
            Some(MediaFormat::Special) => 12,
            Some(MediaFormat::Music) => 5,
            _ => 24,
        }
    }

    /// Taiga `estimateLastAiredEpisodeNumber`: TV only, weekly cadence from the start date in
    /// Japan time minus one day, only trusted for the first 13 weeks, capped at the episode count.
    /// Returns 0 when it cannot be estimated (including when the show has not started yet; Taiga
    /// would return 1 for shows starting within 6 days because of a truncating division).
    pub fn estimate_last_aired_episode(&self, today_jst: &FuzzyDate) -> u32 {
        if self.format != Some(MediaFormat::Tv) {
            return 0;
        }
        let Some(days) = today_jst.days_since(&self.start_date) else {
            return 0;
        };
        let days = days - 1;
        if days < 0 {
            return 0;
        }
        let weeks = (days / 7) as u32;
        let total = self.total_episodes().unwrap_or(0);
        if (total == 0 || weeks < total) && weeks < 13 {
            return weeks + 1;
        }
        total
    }

    /// Best-known last aired episode: AniList's next airing (`episode - 1`) when present,
    /// otherwise the date-based estimate.
    pub fn last_aired_episode(&self, today_jst: &FuzzyDate) -> u32 {
        match self.next_airing {
            Some(n) if n.episode > 0 => n.episode - 1,
            _ => self.estimate_last_aired_episode(today_jst),
        }
    }

    /// [`Self::last_aired_episode`] with a released-episode hint (TORRENTS 7.6, Taiga
    /// `SetLastAiredEpisodeNumber`): the highest episode seen released in a torrent feed raises
    /// the date-based estimate. AniList's next airing stays authoritative; the hint never goes
    /// past the known episode count.
    pub fn last_aired_episode_hinted(&self, today_jst: &FuzzyDate, released: Option<u32>) -> u32 {
        let aired = self.last_aired_episode(today_jst);
        if self.next_airing.is_some_and(|n| n.episode > 0) {
            return aired;
        }
        let released = released.unwrap_or(0);
        let released = match self.total_episodes() {
            Some(total) if released > total => 0,
            _ => released,
        };
        aired.max(released)
    }

    // ---- airing status --------------------------------------------------------------------

    /// Taiga `airingStatus`. The service is trusted when it reports something in the past
    /// (Finished) or a terminal/paused state (Cancelled, Hiatus); otherwise the state is derived
    /// from the dates versus "today in Japan".
    pub fn airing_status(&self, today_jst: &FuzzyDate) -> AiringStatus {
        if let Some(s @ (AiringStatus::Finished | AiringStatus::Cancelled | AiringStatus::Hiatus)) =
            self.status
        {
            return s;
        }
        if self.start_date.is_empty() && self.end_date.is_empty() {
            return AiringStatus::NotYetReleased;
        }
        // Taiga's comparisons use fuzzy ordering: an unknown-year date sorts last, so it is
        // never "before today".
        if !self.end_date.is_empty() && self.end_date < *today_jst {
            return AiringStatus::Finished;
        }
        if !self.start_date.is_empty() && self.start_date <= *today_jst {
            return AiringStatus::Releasing;
        }
        AiringStatus::NotYetReleased
    }

    /// Taiga `isAiredYet` (Finished or Releasing, by service or by dates).
    pub fn is_aired_yet(&self, today_jst: &FuzzyDate) -> bool {
        matches!(
            self.status,
            Some(AiringStatus::Finished | AiringStatus::Releasing)
        ) || matches!(
            self.airing_status(today_jst),
            AiringStatus::Finished | AiringStatus::Releasing
        )
    }

    pub fn is_finished_airing(&self, today_jst: &FuzzyDate) -> bool {
        self.airing_status(today_jst) == AiringStatus::Finished
    }

    /// Taiga `isStale`: metadata should be refetched (never fetched, missing synopsis/genres,
    /// unscored but aired, or older than 1 week (finished) / 1 hour (other)).
    pub fn is_stale(&self, now_unix: i64, today_jst: &FuzzyDate) -> bool {
        if self.fetched_at <= 0
            || self.description.is_empty()
            || self.genres.is_empty()
            || (self.mean_score.is_none() && self.is_aired_yet(today_jst))
        {
            return true;
        }
        let age = now_unix - self.fetched_at;
        if self.airing_status(today_jst) == AiringStatus::Finished {
            age >= WEEK
        } else {
            age >= HOUR
        }
    }
}

// ---- progress / episode validation ------------------------------------------------------

/// Progress bar ratio: unknown total draws as 0.8 (Taiga `getProgressRatio`); capped at 1.
pub fn progress_ratio(progress: u32, total: Option<u32>) -> f32 {
    match total.filter(|&t| t > 0) {
        None => 0.8,
        Some(t) => (progress as f32 / t as f32).min(1.0),
    }
}

/// A plausible episode *count* (0 < n <= 1900).
pub fn is_valid_episode_count(n: u32) -> bool {
    (1..=MAX_EPISODE_COUNT).contains(&n)
}

/// Clamp a progress value to the known total (if any) and to [`MAX_EPISODE_COUNT`].
pub fn clamp_progress(progress: u32, total: Option<u32>) -> u32 {
    let cap = total.filter(|&t| t > 0).unwrap_or(MAX_EPISODE_COUNT);
    progress.min(cap)
}

/// Taiga v1 `IsValidEpisodeNumber(number, total, watched)`: number within `[0, total]` (any when
/// total unknown, up to 1900), not below what was already watched, and not equal to it unless
/// the anime has exactly one episode.
pub fn is_valid_episode_number(number: u32, total: Option<u32>, watched: u32) -> bool {
    let total = total.filter(|&t| t > 0);
    if number > total.unwrap_or(MAX_EPISODE_COUNT) {
        return false;
    }
    if number < watched {
        return false;
    }
    number != watched || total == Some(1)
}

/// Whether a list status implies the entry is "in progress" for update purposes
/// (Taiga: not Completed unless rewatching).
pub fn accepts_episode_updates(status: ListStatus) -> bool {
    status != ListStatus::Completed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tv(episodes: Option<u32>, start: FuzzyDate) -> Anime {
        Anime {
            id: AnimeId(1),
            format: Some(MediaFormat::Tv),
            episodes,
            start_date: start,
            ..Anime::default()
        }
    }

    #[test]
    fn preferred_title_fallbacks() {
        let mut a = Anime::new(AnimeId(1));
        a.titles.romaji = "Shingeki no Kyojin".into();
        a.titles.english = "Attack on Titan".into();
        a.titles.native = "進撃の巨人".into();
        assert_eq!(
            a.preferred_title(TitleLanguage::Romaji, None),
            "Shingeki no Kyojin"
        );
        assert_eq!(
            a.preferred_title(TitleLanguage::English, None),
            "Attack on Titan"
        );
        assert_eq!(a.preferred_title(TitleLanguage::Native, None), "進撃の巨人");
        a.titles.english.clear();
        a.titles.native.clear();
        assert_eq!(
            a.preferred_title(TitleLanguage::English, None),
            "Shingeki no Kyojin"
        );
        assert_eq!(
            a.preferred_title(TitleLanguage::Native, None),
            "Shingeki no Kyojin"
        );
        a.titles.romaji.clear();
        a.titles.user_preferred = "UP".into();
        assert_eq!(a.preferred_title(TitleLanguage::Romaji, None), "UP");
        let s = AnimeUserSettings {
            display_title: "Mine".into(),
            ..Default::default()
        };
        assert_eq!(a.preferred_title(TitleLanguage::English, Some(&s)), "Mine");
        let empty = AnimeUserSettings::default();
        assert_eq!(
            a.preferred_title(TitleLanguage::English, Some(&empty)),
            "UP"
        );
        assert_eq!(
            Anime::default().preferred_title(TitleLanguage::Native, None),
            ""
        );
    }

    #[test]
    fn title_safe_order() {
        let mut a = Anime::default();
        a.titles.native = "N".into();
        assert_eq!(a.title_safe(), "N");
        a.titles.romaji = "R".into();
        assert_eq!(a.title_safe(), "R");
        a.titles.english = "E".into();
        assert_eq!(a.title_safe(), "E");
        a.titles.user_preferred = "U".into();
        assert_eq!(a.title_safe(), "U");
    }

    #[test]
    fn all_titles_order_and_user() {
        let mut a = Anime::default();
        a.titles.romaji = "R".into();
        a.titles.native = "N".into();
        a.titles.user_preferred = "U".into();
        a.synonyms = vec!["S1".into(), "".into(), "S2".into()];
        assert_eq!(
            a.all_titles().collect::<Vec<_>>(),
            ["R", "N", "U", "S1", "S2"]
        );
        let s = AnimeUserSettings {
            display_title: "D".into(),
            synonyms: vec!["US".into()],
            folder: String::new(),
        };
        assert_eq!(
            a.all_titles_with_user(Some(&s)).collect::<Vec<_>>(),
            ["R", "N", "U", "S1", "S2", "D", "US"]
        );
        assert_eq!(a.all_titles_with_user(None).count(), 5);
    }

    #[test]
    fn current_episode_count_rule() {
        let mut a = Anime::default();
        assert_eq!(a.current_episode_count(), None);
        assert_eq!(a.total_episodes_or_unknown(), -1);
        a.episodes = Some(12);
        assert_eq!(a.current_episode_count(), Some(12));
        a.next_airing = Some(NextAiring {
            episode: 5,
            airing_at: 0,
        });
        assert_eq!(a.current_episode_count(), Some(4)); // overrides the total
        a.next_airing = Some(NextAiring {
            episode: 1,
            airing_at: 0,
        });
        assert_eq!(a.current_episode_count(), Some(0));
        a.next_airing = Some(NextAiring {
            episode: 0,
            airing_at: 0,
        });
        assert_eq!(a.current_episode_count(), Some(12));
        a.episodes = Some(0);
        assert_eq!(a.total_episodes(), None);
    }

    #[test]
    fn estimates() {
        let mut a = Anime::default();
        assert_eq!(a.estimate_episode_count(0), 12);
        assert_eq!(a.estimate_episode_count(11), 12);
        assert_eq!(a.estimate_episode_count(12), 26);
        assert_eq!(a.estimate_episode_count(24), 52);
        assert_eq!(a.estimate_episode_count(50), 0);
        a.episodes = Some(13);
        assert_eq!(a.estimate_episode_count(40), 13);
        assert_eq!(a.estimate_episode_length(), 24);
        a.format = Some(MediaFormat::Movie);
        assert_eq!(a.estimate_episode_length(), 90);
        a.format = Some(MediaFormat::Music);
        assert_eq!(a.estimate_episode_length(), 5);
        a.format = Some(MediaFormat::Special);
        assert_eq!(a.estimate_episode_length(), 12);
        a.duration = Some(47);
        assert_eq!(a.estimate_episode_length(), 47);
    }

    #[test]
    fn last_aired_estimate() {
        let start = FuzzyDate::new(2024, 1, 6);
        let a = tv(Some(12), start);
        // start day and the day after: 0 weeks -> episode 1 (days-1 is -1 on the start day -> 0)
        assert_eq!(
            a.estimate_last_aired_episode(&FuzzyDate::new(2024, 1, 5)),
            0
        );
        assert_eq!(
            a.estimate_last_aired_episode(&FuzzyDate::new(2024, 1, 6)),
            0
        );
        assert_eq!(
            a.estimate_last_aired_episode(&FuzzyDate::new(2024, 1, 7)),
            1
        );
        assert_eq!(
            a.estimate_last_aired_episode(&FuzzyDate::new(2024, 1, 13)),
            1
        );
        assert_eq!(
            a.estimate_last_aired_episode(&FuzzyDate::new(2024, 1, 14)),
            2
        );
        // capped by episode count
        assert_eq!(
            a.estimate_last_aired_episode(&FuzzyDate::new(2024, 3, 25)),
            12
        );
        // beyond 13 weeks with unknown count: not reliable -> total (0)
        let b = tv(None, start);
        assert_eq!(
            b.estimate_last_aired_episode(&FuzzyDate::new(2024, 3, 30)),
            12
        );
        assert_eq!(
            b.estimate_last_aired_episode(&FuzzyDate::new(2024, 5, 30)),
            0
        );
        // non-TV and partial start dates
        let mut m = a.clone();
        m.format = Some(MediaFormat::Ova);
        assert_eq!(
            m.estimate_last_aired_episode(&FuzzyDate::new(2024, 2, 1)),
            0
        );
        let p = tv(Some(12), FuzzyDate::new(2024, 1, 0));
        assert_eq!(
            p.estimate_last_aired_episode(&FuzzyDate::new(2024, 2, 1)),
            0
        );
        // TV_SHORT is not TV for Taiga's estimate
        let mut s = a.clone();
        s.format = Some(MediaFormat::TvShort);
        assert_eq!(
            s.estimate_last_aired_episode(&FuzzyDate::new(2024, 2, 1)),
            0
        );
    }

    #[test]
    fn a_passed_airing_time_counts_as_aired() {
        const DAY: i64 = 24 * 60 * 60;
        let next = NextAiring {
            episode: 5,
            airing_at: 100 * DAY,
        };
        assert_eq!(next.episode_at(100 * DAY - 1), 5);
        assert_eq!(next.episode_at(100 * DAY), 6);
        assert_eq!(next.episode_at(106 * DAY), 6);
        assert_eq!(next.episode_at(107 * DAY), 7);
        let unknown = NextAiring {
            airing_at: 0,
            ..next
        };
        assert_eq!(unknown.episode_at(100 * DAY), 5);
    }

    #[test]
    fn last_aired_prefers_next_airing() {
        let mut a = tv(Some(12), FuzzyDate::new(2024, 1, 6));
        a.next_airing = Some(NextAiring {
            episode: 8,
            airing_at: 1,
        });
        assert_eq!(a.last_aired_episode(&FuzzyDate::new(2024, 1, 7)), 7);
    }

    #[test]
    fn released_hint_raises_the_estimate_only() {
        let day = FuzzyDate::new(2024, 1, 14); // estimate: episode 2
        let mut a = tv(Some(12), FuzzyDate::new(2024, 1, 6));
        assert_eq!(a.last_aired_episode_hinted(&day, None), 2);
        assert_eq!(a.last_aired_episode_hinted(&day, Some(1)), 2);
        assert_eq!(a.last_aired_episode_hinted(&day, Some(4)), 4);
        // past the episode count: a bad identification, ignored
        assert_eq!(a.last_aired_episode_hinted(&day, Some(13)), 2);
        // unknown count: trusted
        a.episodes = None;
        assert_eq!(a.last_aired_episode_hinted(&day, Some(20)), 20);
        // AniList's next airing wins
        a.next_airing = Some(NextAiring {
            episode: 3,
            airing_at: 1,
        });
        assert_eq!(a.last_aired_episode_hinted(&day, Some(9)), 2);
    }

    #[test]
    fn airing_status_rules() {
        let today = FuzzyDate::new(2024, 6, 15);
        let mut a = Anime::default();
        assert_eq!(a.airing_status(&today), AiringStatus::NotYetReleased);
        a.status = Some(AiringStatus::Finished);
        assert_eq!(a.airing_status(&today), AiringStatus::Finished);
        assert!(a.is_finished_airing(&today));
        // service says not yet released but dates say airing (stale service data)
        a.status = Some(AiringStatus::NotYetReleased);
        a.start_date = FuzzyDate::new(2024, 6, 1);
        assert_eq!(a.airing_status(&today), AiringStatus::Releasing);
        assert!(a.is_aired_yet(&today));
        a.start_date = FuzzyDate::new(2024, 6, 16);
        assert_eq!(a.airing_status(&today), AiringStatus::NotYetReleased);
        assert!(!a.is_aired_yet(&today));
        a.start_date = FuzzyDate::new(2024, 6, 15);
        assert_eq!(a.airing_status(&today), AiringStatus::Releasing); // start == today
        a.end_date = FuzzyDate::new(2024, 6, 14);
        assert_eq!(a.airing_status(&today), AiringStatus::Finished);
        a.end_date = FuzzyDate::new(2024, 6, 15); // ends today: still airing
        assert_eq!(a.airing_status(&today), AiringStatus::Releasing);
        // year-only start date in the past
        a.end_date = FuzzyDate::EMPTY;
        a.start_date = FuzzyDate::new(2024, 0, 0);
        assert_eq!(a.airing_status(&today), AiringStatus::NotYetReleased);
        a.start_date = FuzzyDate::new(2023, 0, 0);
        assert_eq!(a.airing_status(&today), AiringStatus::Releasing);
        a.status = Some(AiringStatus::Cancelled);
        assert_eq!(a.airing_status(&today), AiringStatus::Cancelled);
        a.status = Some(AiringStatus::Hiatus);
        assert_eq!(a.airing_status(&today), AiringStatus::Hiatus);
    }

    #[test]
    fn staleness() {
        let today = FuzzyDate::new(2024, 6, 15);
        let mut a = Anime::new(AnimeId(1));
        assert!(a.is_stale(1000, &today)); // never fetched
        a.fetched_at = 1_000_000;
        a.description = "d".into();
        a.genres = vec!["Action".into()];
        a.mean_score = Some(70);
        a.status = Some(AiringStatus::Releasing);
        assert!(!a.is_stale(1_000_000 + HOUR - 1, &today));
        assert!(a.is_stale(1_000_000 + HOUR, &today));
        a.status = Some(AiringStatus::Finished);
        assert!(!a.is_stale(1_000_000 + WEEK - 1, &today));
        assert!(a.is_stale(1_000_000 + WEEK, &today));
        a.mean_score = None; // aired but unscored
        assert!(a.is_stale(1_000_001, &today));
        a.status = Some(AiringStatus::NotYetReleased);
        a.start_date = FuzzyDate::new(2025, 1, 1);
        assert!(!a.is_stale(1_000_001, &today)); // unaired: no score expected
        a.genres.clear();
        assert!(a.is_stale(1_000_001, &today));
    }

    #[test]
    fn nsfw_and_misc() {
        let mut a = Anime::default();
        assert!(!a.is_nsfw());
        a.genres.push("Hentai".into());
        assert!(a.is_nsfw());
        a.genres.clear();
        a.is_adult = true;
        assert!(a.is_nsfw());
        assert_eq!(a.age_rating(), AgeRating::R18);
        a.trailer = Some(Trailer {
            id: "abc".into(),
            site: "youtube".into(),
        });
        assert_eq!(a.youtube_trailer_id(), Some("abc"));
        assert_eq!(
            a.trailer_url().as_deref(),
            Some("https://www.youtube.com/watch?v=abc")
        );
        a.trailer = Some(Trailer {
            id: "abc".into(),
            site: "dailymotion".into(),
        });
        assert_eq!(a.youtube_trailer_id(), None);
        assert_eq!(
            a.trailer_url().as_deref(),
            Some("https://www.dailymotion.com/video/abc")
        );
        a.trailer = Some(Trailer {
            id: "abc".into(),
            site: "vimeo".into(),
        });
        assert_eq!(a.trailer_url(), None);
        a.tags = vec![
            Tag {
                name: "A".into(),
                is_spoiler: false,
            },
            Tag {
                name: "B".into(),
                is_spoiler: true,
            },
        ];
        assert_eq!(a.visible_tags().count(), 1);
        a.id = AnimeId(9);
        assert_eq!(a.url(), "https://anilist.co/anime/9");
        a.site_url = Some("https://x".into());
        assert_eq!(a.url(), "https://x");
    }

    #[test]
    fn season_info_fallback() {
        let mut a = Anime::default();
        a.start_date = FuzzyDate::new(2023, 12, 20);
        assert_eq!(a.season_info(), Season::new(SeasonName::Winter, 2024));
        a.season = Some(SeasonName::Fall);
        a.season_year = Some(2023);
        assert_eq!(a.season_info(), Season::new(SeasonName::Fall, 2023));
    }

    #[test]
    fn progress_and_validation() {
        assert_eq!(progress_ratio(5, None), 0.8);
        assert_eq!(progress_ratio(5, Some(0)), 0.8);
        assert_eq!(progress_ratio(6, Some(12)), 0.5);
        assert_eq!(progress_ratio(20, Some(12)), 1.0);
        assert!(is_valid_episode_count(1900));
        assert!(!is_valid_episode_count(1901));
        assert!(!is_valid_episode_count(0));
        assert_eq!(clamp_progress(30, Some(12)), 12);
        assert_eq!(clamp_progress(3000, None), 1900);
        // v1 IsValidEpisodeNumber
        assert!(is_valid_episode_number(4, Some(12), 3));
        assert!(!is_valid_episode_number(3, Some(12), 3));
        assert!(is_valid_episode_number(1, Some(1), 1));
        assert!(!is_valid_episode_number(2, Some(1), 0));
        assert!(!is_valid_episode_number(2, Some(12), 5));
        assert!(!is_valid_episode_number(13, Some(12), 5));
        assert!(is_valid_episode_number(50, None, 5));
        assert!(!is_valid_episode_number(1901, None, 5));
        assert!(accepts_episode_updates(ListStatus::Repeating));
        assert!(!accepts_episode_updates(ListStatus::Completed));
    }

    #[test]
    fn serde_roundtrip() {
        let mut a = Anime::new(AnimeId(21));
        a.format = Some(MediaFormat::Tv);
        a.relations.push(Relation {
            relation_type: RelationType::Sequel,
            id: AnimeId(22),
            format: Some(MediaFormat::Tv),
            status: None,
            title: "Sequel".into(),
        });
        let j = serde_json::to_string(&a).unwrap();
        assert_eq!(serde_json::from_str::<Anime>(&j).unwrap(), a);
        assert_eq!(
            serde_json::from_str::<Anime>(r#"{"id":3}"#).unwrap().id,
            AnimeId(3)
        );
    }
}
