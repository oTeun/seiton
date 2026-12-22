//! List statistics (STAT-01/02/05; Taiga v1 `taiga/stats.cpp`). Pure: the caller passes the
//! list's entries with their anime.
//!
//! Deviation from Taiga: a rewatch in progress (`REPEATING`) also counts the first, completed
//! watch, since AniList only bumps `repeat` when a rewatch is finished.

use std::collections::HashMap;
use std::hash::Hash;

use crate::anime::Anime;
use crate::entry::ListEntry;
use crate::enums::{ListStatus, MediaFormat};
use crate::score::ScoreFormat;

/// Number of bars in the score distribution (1-10, 11-20, ..., 91-100).
pub const SCORE_BUCKETS: usize = 10;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListStats {
    /// Entries in the list (not pending removal).
    pub anime_count: usize,
    /// Entries per group, indexed like [`crate::ListGroup::ALL`].
    pub by_group: [usize; 5],
    /// Watched episodes including completed rewatches.
    pub episodes_watched: u64,
    /// `episodes_watched` times each anime's episode length.
    pub minutes_watched: u64,
    /// Remaining episodes of everything not completed or dropped, times episode length.
    pub minutes_planned: u64,
    /// Entries with a score.
    pub scored: usize,
    /// Mean of the given scores on the internal 0-100 scale (0 when nothing is scored).
    pub mean_score: f64,
    /// Population standard deviation of the given scores (internal scale).
    pub score_deviation: f64,
    /// Scored entries per bucket: index `i` holds scores `10*i+1 ..= 10*(i+1)`.
    pub distribution: [u32; SCORE_BUCKETS],
    /// Remaining episodes of everything not completed or dropped (the episodes behind
    /// `minutes_planned`).
    pub episodes_planned: u64,
    /// Scored entries whose anime has an AniList score.
    pub community_scored: usize,
    /// Mean AniList score (average, else mean; 0-100) of those anime: what everyone else gave
    /// the shows the user scored (0 when there are none).
    pub community_mean: f64,
    /// STAT-05: entries per genre, most first.
    pub genres: Vec<Tally<String>>,
    /// Entries per format, most first; unknown formats are left out.
    pub formats: Vec<Tally<MediaFormat>>,
    /// Entries per main studio, most first.
    pub studios: Vec<Tally<String>>,
    /// Entries per release year as the list's year filter reads it, oldest first.
    pub years: Vec<Tally<u16>>,
}

/// One bar of a breakdown: the entries that share `key`, and the user's scores among them.
#[derive(Clone, Debug, PartialEq)]
pub struct Tally<K> {
    pub key: K,
    pub count: usize,
    scored: usize,
    score_sum: u64,
}

impl<K> Tally<K> {
    fn new(key: K) -> Self {
        Tally {
            key,
            count: 0,
            scored: 0,
            score_sum: 0,
        }
    }

    /// Mean of the user's scores in this bar on the internal 0-100 scale; `None` when none
    /// of its entries is scored.
    pub fn mean_score(&self) -> Option<f64> {
        (self.scored > 0).then(|| self.score_sum as f64 / self.scored as f64)
    }
}

/// Counts entries per key in first-seen order, then sorts most first (ties keep that order).
struct Counter<K> {
    index: HashMap<K, usize>,
    rows: Vec<Tally<K>>,
}

impl<K: Clone + Eq + Hash> Counter<K> {
    fn new() -> Self {
        Counter {
            index: HashMap::new(),
            rows: Vec::new(),
        }
    }

    fn add(&mut self, key: &K, score: u8) {
        let i = *self.index.entry(key.clone()).or_insert_with(|| {
            self.rows.push(Tally::new(key.clone()));
            self.rows.len() - 1
        });
        let row = &mut self.rows[i];
        row.count += 1;
        if score > 0 {
            row.scored += 1;
            row.score_sum += u64::from(score.min(100));
        }
    }

    fn most_first(mut self) -> Vec<Tally<K>> {
        self.rows.sort_by_key(|t| std::cmp::Reverse(t.count));
        self.rows
    }
}

impl ListStats {
    pub fn compute<'a>(items: impl IntoIterator<Item = (&'a ListEntry, &'a Anime)>) -> Self {
        let mut s = ListStats::default();
        let mut scores: Vec<f64> = Vec::new();
        let mut community: Vec<f64> = Vec::new();
        let (mut genres, mut formats, mut studios, mut years) = (
            Counter::new(),
            Counter::new(),
            Counter::new(),
            Counter::new(),
        );
        for (entry, anime) in items {
            if entry.pending_delete {
                continue;
            }
            s.anime_count += 1;
            s.by_group[entry.group() as usize] += 1;

            let length = u64::from(anime.estimate_episode_length());
            let total = u64::from(anime.total_episodes().unwrap_or(0));
            let full_watches =
                u64::from(entry.repeat) + u64::from(entry.status == ListStatus::Repeating);
            let watched = u64::from(entry.progress) + full_watches * total;
            s.episodes_watched += watched;
            s.minutes_watched += watched * length;

            if !matches!(entry.status, ListStatus::Completed | ListStatus::Dropped) {
                let expected = u64::from(anime.estimate_episode_count(entry.progress));
                let remaining = expected.saturating_sub(u64::from(entry.progress));
                s.episodes_planned += remaining;
                s.minutes_planned += remaining * length;
            }

            if entry.score > 0 {
                let score = entry.score.min(100);
                scores.push(f64::from(score));
                s.distribution[usize::from((score - 1) / 10)] += 1;
                if let Some(c) = anime.average_score.or(anime.mean_score).filter(|c| *c > 0) {
                    community.push(f64::from(c.min(100)));
                }
            }

            for g in &anime.genres {
                genres.add(g, entry.score);
            }
            if let Some(f) = anime.format {
                formats.add(&f, entry.score);
            }
            for st in &anime.studios {
                studios.add(st, entry.score);
            }
            if let Some(y) = crate::query::year_of(anime) {
                years.add(&y, entry.score);
            }
        }
        s.genres = genres.most_first();
        s.formats = formats.most_first();
        s.studios = studios.most_first();
        s.years = years.rows;
        s.years.sort_by_key(|t| t.key);
        s.community_scored = community.len();
        if !community.is_empty() {
            s.community_mean = community.iter().sum::<f64>() / community.len() as f64;
        }
        s.scored = scores.len();
        if !scores.is_empty() {
            let n = scores.len() as f64;
            s.mean_score = scores.iter().sum::<f64>() / n;
            let var = scores
                .iter()
                .map(|v| (v - s.mean_score).powi(2))
                .sum::<f64>()
                / n;
            s.score_deviation = var.sqrt();
        }
        s
    }

    /// Height of each distribution bar relative to the tallest (0.0-1.0).
    pub fn distribution_ratios(&self) -> [f32; SCORE_BUCKETS] {
        let max = self.distribution.iter().copied().max().unwrap_or(0).max(1);
        self.distribution.map(|n| n as f32 / max as f32)
    }
}

/// One column of the release-year chart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum YearSpan {
    Year(u16),
    /// Every year before this one, folded into the first column.
    Before(u16),
}

/// The release-year chart's columns, oldest first: every year from the oldest to the newest
/// (empty years included, so the axis is even), at most `max` columns. A longer range folds
/// its oldest years into one [`YearSpan::Before`] column.
pub fn year_columns(years: &[Tally<u16>], max: usize) -> Vec<(YearSpan, usize)> {
    let (Some(first), Some(last)) = (years.first(), years.last()) else {
        return Vec::new();
    };
    let max = max.max(2);
    let (first, last) = (first.key, last.key);
    let count = |y: u16| years.iter().find(|t| t.key == y).map_or(0, |t| t.count);
    if usize::from(last - first) < max {
        return (first..=last)
            .map(|y| (YearSpan::Year(y), count(y)))
            .collect();
    }
    let start = last - (max as u16 - 2);
    let older = years
        .iter()
        .filter(|t| t.key < start)
        .map(|t| t.count)
        .sum();
    std::iter::once((YearSpan::Before(start), older))
        .chain((start..=last).map(|y| (YearSpan::Year(y), count(y))))
        .collect()
}

/// A 0-100 score in the user's format as a bare number ("8.2", "82", "4.1"), for per-bar
/// means and comparisons. `None` when there is no score.
pub fn format_score_value(format: ScoreFormat, score: Option<f64>) -> Option<String> {
    let v = score.filter(|v| *v > 0.0)?;
    let d = if format == ScoreFormat::Point100 {
        0
    } else {
        1
    };
    Some(format!("{:.*}", d, shown(format, v)))
}

/// The user's mean minus AniList's for the same anime, signed, in the user's format units at
/// the mean's precision ("+0.40", "-3.0", "0.00" with a plus-minus sign); `None` without
/// both means.
pub fn format_score_delta(format: ScoreFormat, stats: &ListStats) -> Option<String> {
    if stats.scored == 0 || stats.community_scored == 0 {
        return None;
    }
    let delta = shown(format, stats.mean_score) - shown(format, stats.community_mean);
    let text = format!("{:.*}", decimals(format), delta.abs());
    if text.trim_start_matches(['0', '.']).is_empty() {
        return Some(format!("\u{00b1}{text}"));
    }
    Some(format!(
        "{}{text}",
        if delta > 0.0 { "+" } else { "\u{2212}" }
    ))
}

/// Bar labels in the user's score format: the top score of each bucket.
pub fn distribution_labels(format: ScoreFormat) -> [String; SCORE_BUCKETS] {
    std::array::from_fn(|i| format.format(((i + 1) * 10) as u8))
}

/// `(divisor, offset)` mapping the internal 0-100 scale onto a format's own numbers:
/// `shown = (internal + offset) / divisor` (POINT_5: 10→1 ... 90→5; POINT_3: 35→1 ... 85→3).
fn scale(format: ScoreFormat) -> (f64, f64) {
    match format {
        ScoreFormat::Point100 => (1.0, 0.0),
        ScoreFormat::Point10Decimal | ScoreFormat::Point10 => (10.0, 0.0),
        ScoreFormat::Point5 => (20.0, 10.0),
        ScoreFormat::Point3 => (25.0, -10.0),
    }
}

/// A 0-100 mean on the format's own numbers. Scores given on a finer scale can lie past the
/// last star or smiley (95 against 85), so the short scales stop at their ends.
fn shown(format: ScoreFormat, score: f64) -> f64 {
    let (div, off) = scale(format);
    let v = (score + off) / div;
    match format {
        ScoreFormat::Point5 => v.clamp(1.0, 5.0),
        ScoreFormat::Point3 => v.clamp(1.0, 3.0),
        _ => v,
    }
}

fn scale_suffix(format: ScoreFormat) -> &'static str {
    match format {
        ScoreFormat::Point5 => " / 5",
        ScoreFormat::Point3 => " / 3",
        _ => "",
    }
}

fn decimals(format: ScoreFormat) -> usize {
    if format == ScoreFormat::Point100 {
        1
    } else {
        2
    }
}

/// Mean score in the user's format ("72.4", "7.24", "3.60 / 5"); `placeholder` if none.
pub fn format_mean_score(format: ScoreFormat, stats: &ListStats, placeholder: &str) -> String {
    if stats.scored == 0 {
        return placeholder.to_owned();
    }
    format!(
        "{}{}",
        format_score(format, stats.mean_score),
        scale_suffix(format)
    )
}

/// A 0-100 mean in the user's format at the precision of [`format_mean_score`], without the
/// scale suffix ("82.0", "8.20", "4.10").
pub fn format_score(format: ScoreFormat, score: f64) -> String {
    format!("{:.*}", decimals(format), shown(format, score))
}

/// Standard deviation in the user's format's units; `placeholder` if nothing is scored.
pub fn format_deviation(format: ScoreFormat, stats: &ListStats, placeholder: &str) -> String {
    if stats.scored == 0 {
        return placeholder.to_owned();
    }
    let (div, _) = scale(format);
    format!("{:.*}", decimals(format), stats.score_deviation / div)
}

fn plural(n: u64, unit: &str) -> String {
    if n == 1 {
        format!("1 {unit}")
    } else {
        format!("{n} {unit}s")
    }
}

/// "2 years, 3 days, 4 hours, 5 minutes" (zero parts left out; "0 minutes" for nothing).
pub fn format_long_duration(minutes: u64) -> String {
    const HOUR: u64 = 60;
    const DAY: u64 = 24 * HOUR;
    const YEAR: u64 = 365 * DAY;
    let parts = [
        (minutes / YEAR, "year"),
        (minutes % YEAR / DAY, "day"),
        (minutes % DAY / HOUR, "hour"),
        (minutes % HOUR, "minute"),
    ];
    let text: Vec<String> = parts
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, unit)| plural(*n, unit))
        .collect();
    if text.is_empty() {
        "0 minutes".into()
    } else {
        text.join(", ")
    }
}

/// The two largest non-zero units, abbreviated: "6 d 15 h", "1 y 3 d", "42 min" (UX.md
/// D7; [`format_long_duration`] gives the full value).
pub fn format_short_duration(minutes: u64) -> String {
    const HOUR: u64 = 60;
    const DAY: u64 = 24 * HOUR;
    const YEAR: u64 = 365 * DAY;
    let parts = [
        (minutes / YEAR, "y"),
        (minutes % YEAR / DAY, "d"),
        (minutes % DAY / HOUR, "h"),
        (minutes % HOUR, "min"),
    ];
    let text: Vec<String> = parts
        .iter()
        .skip_while(|(n, _)| *n == 0)
        .take(2)
        .filter(|(n, _)| *n > 0)
        .map(|(n, unit)| format!("{n} {unit}"))
        .collect();
    if text.is_empty() {
        "0 min".into()
    } else {
        text.join(" ")
    }
}

/// "0 B", "512 B", "1.5 KB", "12.3 MB" (binary units).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enums::MediaFormat;
    use crate::ids::AnimeId;

    fn anime(id: u32, episodes: Option<u32>, duration: Option<u32>) -> Anime {
        let mut a = Anime::new(AnimeId(id));
        a.episodes = episodes;
        a.duration = duration;
        a.format = Some(MediaFormat::Tv);
        a
    }

    fn entry(id: u32, status: ListStatus, progress: u32, score: u8, repeat: u32) -> ListEntry {
        let mut e = ListEntry::new(AnimeId(id));
        e.status = status;
        e.progress = progress;
        e.score = score;
        e.repeat = repeat;
        e
    }

    #[test]
    fn counts_episodes_time_and_plans() {
        let a = [
            anime(1, Some(12), Some(24)),
            anime(2, Some(24), Some(20)),
            anime(3, None, None), // unknown count and length: 12 eps (estimate) x 24 min
            anime(4, Some(10), Some(30)),
            anime(5, Some(12), Some(24)),
        ];
        let e = [
            // Completed twice more: 12 + 2 x 12 = 36 episodes.
            entry(1, ListStatus::Completed, 12, 80, 2),
            // Watching 5/24: 5 watched, 19 planned.
            entry(2, ListStatus::Current, 5, 0, 0),
            // Planning, unknown count: 12 planned.
            entry(3, ListStatus::Planning, 0, 0, 0),
            // Rewatching episode 3: first watch (10) + 3; 7 planned.
            entry(4, ListStatus::Repeating, 3, 60, 0),
            // Dropped: nothing planned.
            entry(5, ListStatus::Dropped, 2, 0, 0),
        ];
        let s = ListStats::compute(e.iter().zip(a.iter()));
        assert_eq!(s.anime_count, 5);
        assert_eq!(s.by_group, [2, 1, 0, 1, 1]);
        assert_eq!(s.episodes_watched, 36 + 5 + 13 + 2);
        assert_eq!(s.minutes_watched, 36 * 24 + 5 * 20 + 13 * 30 + 2 * 24);
        assert_eq!(s.minutes_planned, 19 * 20 + 12 * 24 + 7 * 30);
    }

    #[test]
    fn breakdowns_and_episodes_left() {
        let mut a1 = anime(1, Some(12), Some(24));
        a1.genres = vec!["Action".into(), "Drama".into()];
        a1.studios = vec!["Bones".into()];
        a1.season_year = Some(2019);
        a1.average_score = Some(70);
        let mut a2 = anime(2, Some(24), Some(24));
        a2.genres = vec!["Drama".into()];
        a2.studios = vec!["Bones".into(), "MAPPA".into()];
        a2.format = Some(MediaFormat::Movie);
        a2.season_year = Some(2021);
        a2.mean_score = Some(90); // no average: the mean stands in
        let mut a3 = anime(3, Some(10), Some(24));
        a3.genres = vec!["Comedy".into()];
        a3.format = None;
        let e = [
            entry(1, ListStatus::Completed, 12, 80, 0),
            entry(2, ListStatus::Current, 4, 60, 0),
            entry(3, ListStatus::Planning, 0, 0, 0),
        ];
        let s = ListStats::compute(e.iter().zip([&a1, &a2, &a3]));
        assert_eq!(s.episodes_planned, 20 + 10);

        let genres: Vec<_> = s.genres.iter().map(|t| (t.key.as_str(), t.count)).collect();
        // Most first; ties keep first-seen order.
        assert_eq!(genres, [("Drama", 2), ("Action", 1), ("Comedy", 1)]);
        assert_eq!(s.genres[0].mean_score(), Some(70.0));
        assert_eq!(s.genres[2].mean_score(), None);
        let formats: Vec<_> = s.formats.iter().map(|t| (t.key, t.count)).collect();
        assert_eq!(formats, [(MediaFormat::Tv, 1), (MediaFormat::Movie, 1)]);
        assert_eq!(s.studios[0].key, "Bones");
        assert_eq!(s.studios[0].count, 2);
        let years: Vec<_> = s.years.iter().map(|t| (t.key, t.count)).collect();
        assert_eq!(years, [(2019, 1), (2021, 1)]);

        assert_eq!(s.community_scored, 2);
        assert!((s.community_mean - 80.0).abs() < 1e-9);
        // The user's 70 against AniList's 80.
        assert_eq!(
            format_score_delta(ScoreFormat::Point10Decimal, &s).as_deref(),
            Some("\u{2212}1.00")
        );
        assert_eq!(
            format_score_delta(ScoreFormat::Point100, &s).as_deref(),
            Some("\u{2212}10.0")
        );
        assert_eq!(format_score(ScoreFormat::Point10, s.community_mean), "8.00");
        let even = ListStats {
            scored: 1,
            mean_score: 80.04,
            community_scored: 1,
            community_mean: 80.0,
            ..Default::default()
        };
        assert_eq!(
            format_score_delta(ScoreFormat::Point10, &even).as_deref(),
            Some("\u{00b1}0.00")
        );
        assert_eq!(
            format_score_delta(ScoreFormat::Point10, &ListStats::default()),
            None
        );
    }

    #[test]
    fn year_columns_fill_gaps_and_fold_the_oldest() {
        let t = |key: u16, count: usize| Tally {
            key,
            count,
            scored: 0,
            score_sum: 0,
        };
        assert!(year_columns(&[], 10).is_empty());
        assert_eq!(
            year_columns(&[t(2019, 2), t(2021, 1)], 10),
            [
                (YearSpan::Year(2019), 2),
                (YearSpan::Year(2020), 0),
                (YearSpan::Year(2021), 1)
            ]
        );
        // 1990..=2024 in 4 columns: before 2022, then 2022, 2023, 2024.
        let cols = year_columns(&[t(1990, 3), t(2010, 2), t(2023, 1), t(2024, 4)], 4);
        assert_eq!(
            cols,
            [
                (YearSpan::Before(2022), 5),
                (YearSpan::Year(2022), 0),
                (YearSpan::Year(2023), 1),
                (YearSpan::Year(2024), 4)
            ]
        );
        // Exactly `max` years still fit without folding.
        assert_eq!(year_columns(&[t(2021, 1), t(2024, 1)], 4).len(), 4);
    }

    #[test]
    fn score_values_in_format() {
        assert_eq!(
            format_score_value(ScoreFormat::Point10, Some(82.4)).as_deref(),
            Some("8.2")
        );
        assert_eq!(
            format_score_value(ScoreFormat::Point100, Some(82.4)).as_deref(),
            Some("82")
        );
        assert_eq!(
            format_score_value(ScoreFormat::Point5, Some(80.0)).as_deref(),
            Some("4.5")
        );
        assert_eq!(format_score_value(ScoreFormat::Point10, None), None);
        // Given on a finer scale: never past the ends of the short ones.
        for (f, top) in [(ScoreFormat::Point5, "5.0"), (ScoreFormat::Point3, "3.0")] {
            assert_eq!(format_score_value(f, Some(100.0)).as_deref(), Some(top));
            assert_eq!(format_score_value(f, Some(5.0)).as_deref(), Some("1.0"));
        }
    }

    #[test]
    fn pending_removals_are_ignored() {
        let a = anime(1, Some(12), Some(24));
        let mut e = entry(1, ListStatus::Completed, 12, 90, 0);
        e.pending_delete = true;
        let s = ListStats::compute([(&e, &a)]);
        assert_eq!(s, ListStats::default());
    }

    #[test]
    fn mean_deviation_and_distribution() {
        let a = anime(1, Some(1), None);
        let e: Vec<ListEntry> = [100u8, 80, 60, 60, 0, 1, 10, 11]
            .iter()
            .map(|&score| entry(1, ListStatus::Completed, 1, score, 0))
            .collect();
        let s = ListStats::compute(e.iter().map(|e| (e, &a)));
        assert_eq!(s.scored, 7);
        let scores = [100.0, 80.0, 60.0, 60.0, 1.0, 10.0, 11.0];
        let mean = scores.iter().sum::<f64>() / 7.0;
        assert!((s.mean_score - mean).abs() < 1e-9);
        let dev = (scores.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / 7.0).sqrt();
        assert!((s.score_deviation - dev).abs() < 1e-9);
        // 1 and 10 share the first bar, 11 is the second; 100 the last.
        assert_eq!(s.distribution, [2, 1, 0, 0, 0, 2, 0, 1, 0, 1]);
        let r = s.distribution_ratios();
        assert_eq!(r[0], 1.0);
        assert_eq!(r[1], 0.5);
        assert_eq!(r[2], 0.0);
        // Nothing scored: flat zero bars, no division by zero.
        assert_eq!(ListStats::default().distribution_ratios(), [0.0; 10]);
    }

    #[test]
    fn format_aware_labels_and_means() {
        let l = distribution_labels(ScoreFormat::Point10);
        assert_eq!(l[0], "1");
        assert_eq!(l[9], "10");
        assert_eq!(distribution_labels(ScoreFormat::Point100)[4], "50");
        assert_eq!(distribution_labels(ScoreFormat::Point10Decimal)[6], "7.0");

        let s = ListStats {
            scored: 2,
            mean_score: 72.5,
            score_deviation: 12.5,
            ..Default::default()
        };
        assert_eq!(format_mean_score(ScoreFormat::Point100, &s, "-"), "72.5");
        assert_eq!(format_mean_score(ScoreFormat::Point10, &s, "-"), "7.25");
        assert_eq!(
            format_deviation(ScoreFormat::Point10Decimal, &s, "-"),
            "1.25"
        );
        assert_eq!(format_deviation(ScoreFormat::Point100, &s, "-"), "12.5");
        let s5 = ListStats {
            scored: 1,
            mean_score: 90.0,
            ..Default::default()
        };
        assert_eq!(format_mean_score(ScoreFormat::Point5, &s5, "-"), "5.00 / 5");
        let s3 = ListStats {
            scored: 1,
            mean_score: 60.0,
            ..Default::default()
        };
        assert_eq!(format_mean_score(ScoreFormat::Point3, &s3, "-"), "2.00 / 3");
        assert_eq!(
            format_mean_score(ScoreFormat::Point100, &ListStats::default(), "-"),
            "-"
        );
    }

    #[test]
    fn durations_and_sizes() {
        assert_eq!(format_long_duration(0), "0 minutes");
        assert_eq!(format_long_duration(1), "1 minute");
        assert_eq!(format_long_duration(61), "1 hour, 1 minute");
        assert_eq!(format_long_duration(24 * 60 * 2 + 30), "2 days, 30 minutes");
        assert_eq!(format_short_duration(6 * 1440 + 15 * 60 + 42), "6 d 15 h");
        assert_eq!(format_short_duration(2 * 1440 + 30), "2 d");
        assert_eq!(format_short_duration(42), "42 min");
        assert_eq!(format_short_duration(0), "0 min");
        assert_eq!(
            format_long_duration(365 * 24 * 60 + 24 * 60 + 60),
            "1 year, 1 day, 1 hour"
        );
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
    }
}
