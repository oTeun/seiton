//! UI formatting rules (UI-14, Taiga `gui/utils/format.cpp`). All pure; times are passed in.

use crate::date::{FuzzyDate, utc_today};
use crate::enums::{AiringStatus, ListStatus, MediaFormat};
use crate::season::{Season, SeasonName};

pub use crate::html::strip_html;

/// Taiga list status names. Rewatching displays as "Watching".
pub fn list_status_name(status: ListStatus) -> &'static str {
    status.group().name()
}

/// Airing status: Airing / Finished / Not yet aired / Cancelled / On hiatus / Unknown.
pub fn airing_status_name(status: Option<AiringStatus>) -> &'static str {
    match status {
        None => "Unknown",
        Some(AiringStatus::Releasing) => "Airing",
        Some(AiringStatus::Finished) => "Finished",
        Some(AiringStatus::NotYetReleased) => "Not yet aired",
        Some(AiringStatus::Cancelled) => "Cancelled",
        Some(AiringStatus::Hiatus) => "On hiatus",
    }
}

/// Media format names: TV, TV Short, Movie, Special, OVA, ONA, Music, Unknown.
pub fn format_name(format: Option<MediaFormat>) -> &'static str {
    match format {
        None => "Unknown",
        Some(MediaFormat::Tv) => "TV",
        Some(MediaFormat::TvShort) => "TV Short",
        Some(MediaFormat::Movie) => "Movie",
        Some(MediaFormat::Special) => "Special",
        Some(MediaFormat::Ova) => "OVA",
        Some(MediaFormat::Ona) => "ONA",
        Some(MediaFormat::Music) => "Music",
    }
}

pub fn season_name(name: Option<SeasonName>) -> &'static str {
    name.map_or("Unknown", SeasonName::label)
}

/// "Winter 2024", "2024" (year only), "Winter" (name only), or `placeholder`.
pub fn format_season(season: &Season, placeholder: &str) -> String {
    match (season.name, season.year) {
        (None, 0) => placeholder.to_owned(),
        (None, y) => y.to_string(),
        (Some(n), 0) => n.label().to_owned(),
        (Some(n), y) => format!("{} {y}", n.label()),
    }
}

/// Positive number as text with thousands separators ("887,238"), else `placeholder`.
pub fn format_number(value: i64, placeholder: &str) -> String {
    if value <= 0 {
        return placeholder.to_owned();
    }
    // Digits in groups of three ("887,238"), so large counts read at a glance.
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Episode length: "24 min", "1 hr 30 min", "2 hr"; `placeholder` for 0.
pub fn format_duration_minutes(minutes: u32, placeholder: &str) -> String {
    match (minutes / 60, minutes % 60) {
        (0, 0) => placeholder.to_owned(),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} hr"),
        (h, m) => format!("{h} hr {m} min"),
    }
}

/// Playback clock: "05:03" or "1:02:03" style (`hh:mm:ss` with padded hours like Taiga: "01:02:03").
pub fn format_clock(total_seconds: u64) -> String {
    let (h, m, s) = (
        total_seconds / 3600,
        total_seconds / 60 % 60,
        total_seconds % 60,
    );
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

fn plural(n: i64, unit: &str) -> String {
    if n == 1 {
        format!("1 {unit}")
    } else {
        format!("{n} {unit}s")
    }
}

/// Taiga `formatAsRelativeTime`: "a moment ago", "3 hours ago", "in 2 days". `time == 0` means
/// unknown and yields `placeholder`.
///
/// Buckets (on the absolute difference): < 90 s "a moment"; < 45 min minutes; < 22 h hours;
/// < 25 d days; < 345 d months (30.44 d); else years (365.24 d); each rounded to nearest.
pub fn format_relative_time(time: i64, now: i64, placeholder: &str) -> String {
    if time == 0 {
        return placeholder.to_owned();
    }
    let diff = now - time;
    let secs = diff.unsigned_abs() as f64;
    let (minutes, hours, days) = (secs / 60.0, secs / 3600.0, secs / 86_400.0);
    let text = if secs < 90.0 {
        "a moment".to_owned()
    } else if minutes < 45.0 {
        plural(minutes.round() as i64, "minute")
    } else if hours < 22.0 {
        plural(hours.round() as i64, "hour")
    } else if days < 25.0 {
        plural(days.round() as i64, "day")
    } else if days < 345.0 {
        plural((secs / 2_629_746.0).round() as i64, "month")
    } else {
        plural((secs / 31_556_952.0).round() as i64, "year")
    };
    if diff < 0 {
        format!("in {text}")
    } else {
        format!("{text} ago")
    }
}

/// `text` cut in the middle to at most `max` characters, keeping its last `tail` (UX.md 4.4:
/// a torrent title keeps its episode suffix visible). Shorter text is unchanged.
pub fn truncate_middle(text: &str, max: usize, tail: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max || max <= tail + 1 {
        return text.to_string();
    }
    let head = max - tail - 1;
    let mut out: String = chars[..head]
        .iter()
        .collect::<String>()
        .trim_end()
        .to_string();
    out.push('\u{2026}');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// The one freshness wording for downloaded data (UX.md C5): "Updated 2 hours ago", or
/// "Not updated yet" before the first download.
pub fn freshness(fetched_at: Option<i64>, now: i64) -> String {
    match fetched_at {
        Some(at) if at != 0 => format!("Updated {}", format_relative_time(at, now, "earlier")),
        _ => "Not updated yet".to_owned(),
    }
}

/// Episode number list to "a-b" (leading zeros stripped, "0" kept); single value when first ==
/// last; `placeholder` for none. Taiga `formatEpisodeNumbers`.
pub fn format_episode_numbers(numbers: &[impl AsRef<str>], placeholder: &str) -> String {
    let (Some(first), Some(last)) = (numbers.first(), numbers.last()) else {
        return placeholder.to_owned();
    };
    let norm = |s: &str| -> String {
        if s == "0" {
            return s.to_owned();
        }
        match s.find(|c| c != '0') {
            Some(i) => s[i..].to_owned(),
            None => s.to_owned(),
        }
    };
    let (a, b) = (norm(first.as_ref()), norm(last.as_ref()));
    if a == b { a } else { format!("{a}-{b}") }
}

/// "3" or "3-5" for numeric ranges.
pub fn format_episode_range(first: u32, last: u32) -> String {
    if first == last {
        first.to_string()
    } else {
        format!("{first}-{last}")
    }
}

/// Progress text: "3/12", "3/?" when the total is unknown.
pub fn format_progress(progress: u32, total: Option<u32>) -> String {
    match total.filter(|&t| t > 0) {
        Some(t) => format!("{progress}/{t}"),
        None => format!("{progress}/?"),
    }
}

/// "A to B" for two dates ("A" when equal); unknown ends show `placeholder`.
pub fn format_date_range(from: &FuzzyDate, to: &FuzzyDate, placeholder: &str) -> String {
    if from == to {
        return from.display(placeholder);
    }
    format!(
        "{} to {}",
        from.display(placeholder),
        to.display(placeholder)
    )
}

/// Unix timestamp as a UTC date ("5 Feb 2024"); `placeholder` for 0.
pub fn format_timestamp(time: i64, placeholder: &str) -> String {
    if time == 0 {
        placeholder.to_owned()
    } else {
        utc_today(time).display(placeholder)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn freshness_wording() {
        assert_eq!(freshness(None, 10_000), "Not updated yet");
        assert_eq!(
            freshness(Some(10_000 - 7_200), 10_000),
            "Updated 2 hours ago"
        );
    }

    use super::*;

    #[test]
    fn names() {
        assert_eq!(list_status_name(ListStatus::Repeating), "Watching");
        assert_eq!(list_status_name(ListStatus::Current), "Watching");
        assert_eq!(list_status_name(ListStatus::Paused), "Paused");
        assert_eq!(list_status_name(ListStatus::Planning), "Planning");
        assert_eq!(airing_status_name(Some(AiringStatus::Releasing)), "Airing");
        assert_eq!(
            airing_status_name(Some(AiringStatus::NotYetReleased)),
            "Not yet aired"
        );
        assert_eq!(airing_status_name(None), "Unknown");
        assert_eq!(format_name(Some(MediaFormat::Ova)), "OVA");
        assert_eq!(format_name(Some(MediaFormat::Tv)), "TV");
        assert_eq!(format_name(None), "Unknown");
    }

    #[test]
    fn season_text() {
        assert_eq!(
            format_season(&Season::new(SeasonName::Winter, 2024), "-"),
            "Winter 2024"
        );
        assert_eq!(
            format_season(
                &Season {
                    name: None,
                    year: 2024
                },
                "-"
            ),
            "2024"
        );
        assert_eq!(
            format_season(
                &Season {
                    name: Some(SeasonName::Fall),
                    year: 0
                },
                "-"
            ),
            "Fall"
        );
        assert_eq!(format_season(&Season::UNKNOWN, "-"), "-");
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration_minutes(24, "-"), "24 min");
        assert_eq!(format_duration_minutes(60, "-"), "1 hr");
        assert_eq!(format_duration_minutes(90, "-"), "1 hr 30 min");
        assert_eq!(format_duration_minutes(125, "-"), "2 hr 5 min");
        assert_eq!(format_duration_minutes(0, "-"), "-");
        assert_eq!(format_duration_minutes(59, "-"), "59 min");
        assert_eq!(format_clock(5), "00:05");
        assert_eq!(format_clock(3723), "01:02:03");
    }

    #[test]
    fn relative_times() {
        let now = 1_700_000_000;
        assert_eq!(format_relative_time(0, now, "never"), "never");
        assert_eq!(format_relative_time(now - 30, now, ""), "a moment ago");
        assert_eq!(format_relative_time(now + 89, now, ""), "in a moment");
        assert_eq!(format_relative_time(now - 90, now, ""), "2 minutes ago"); // 1.5 rounds up
        assert_eq!(
            format_relative_time(now - 60 * 60 * 3, now, ""),
            "3 hours ago"
        );
        assert_eq!(
            format_relative_time(now - 44 * 60, now, ""),
            "44 minutes ago"
        );
        assert_eq!(format_relative_time(now - 45 * 60, now, ""), "1 hour ago"); // 0.75h -> 1
        assert_eq!(format_relative_time(now + 2 * 86_400, now, ""), "in 2 days");
        assert_eq!(format_relative_time(now - 22 * 3600, now, ""), "1 day ago");
        assert_eq!(
            format_relative_time(now - 24 * 86_400, now, ""),
            "24 days ago"
        );
        assert_eq!(
            format_relative_time(now - 25 * 86_400, now, ""),
            "1 month ago"
        );
        assert_eq!(
            format_relative_time(now - 100 * 86_400, now, ""),
            "3 months ago"
        );
        assert_eq!(
            format_relative_time(now - 345 * 86_400, now, ""),
            "1 year ago"
        );
        assert_eq!(
            format_relative_time(now + 800 * 86_400, now, ""),
            "in 2 years"
        );
    }

    #[test]
    fn episode_ranges() {
        assert_eq!(format_episode_numbers(&["01", "02", "03"], "-"), "1-3");
        assert_eq!(format_episode_numbers(&["05"], "-"), "5");
        assert_eq!(format_episode_numbers(&["0"], "-"), "0");
        assert_eq!(format_episode_numbers(&["00"], "-"), "00");
        assert_eq!(format_episode_numbers(&["01", "01"], "-"), "1");
        assert_eq!(format_episode_numbers(&Vec::<String>::new(), "-"), "-");
        assert_eq!(format_episode_numbers(&["1v2".to_string()], "-"), "1v2");
        assert_eq!(format_episode_range(3, 3), "3");
        assert_eq!(format_episode_range(3, 5), "3-5");
        assert_eq!(format_progress(3, Some(12)), "3/12");
        assert_eq!(format_progress(3, None), "3/?");
        assert_eq!(format_progress(3, Some(0)), "3/?");
    }

    #[test]
    fn dates() {
        let a = FuzzyDate::new(2024, 1, 5);
        let b = FuzzyDate::new(2024, 3, 22);
        assert_eq!(format_date_range(&a, &b, "?"), "5 Jan 2024 to 22 Mar 2024");
        assert_eq!(format_date_range(&a, &a, "?"), "5 Jan 2024");
        assert_eq!(
            format_date_range(&a, &FuzzyDate::EMPTY, "?"),
            "5 Jan 2024 to ?"
        );
        assert_eq!(
            format_date_range(&FuzzyDate::EMPTY, &FuzzyDate::EMPTY, "?"),
            "?"
        );
        assert_eq!(format_timestamp(0, "-"), "-");
        assert_eq!(format_timestamp(1_704_067_200, "-"), "1 Jan 2024");
        assert_eq!(format_number(0, "-"), "-");
        assert_eq!(format_number(12, "-"), "12");
        assert_eq!(format_number(999, "-"), "999");
        assert_eq!(format_number(1000, "-"), "1,000");
        assert_eq!(format_number(887238, "-"), "887,238");
        assert_eq!(season_name(None), "Unknown");
    }

    #[test]
    fn middle_truncation_keeps_the_episode_suffix() {
        let t =
            "[SubsPlease] Sousou no Frieren Season 2 Special Edition - 07 (1080p) [ABCD1234].mkv";
        let cut = truncate_middle(t, 48, 28);
        assert!(cut.chars().count() <= 48);
        assert!(cut.ends_with("- 07 (1080p) [ABCD1234].mkv"));
        assert!(cut.starts_with("[SubsPlease] Sou"));
        assert_eq!(truncate_middle("short", 40, 24), "short");
    }
}
