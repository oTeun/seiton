//! Partial dates (AniList `FuzzyDate`) and civil-calendar helpers.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// Date with optional parts; `0` means unknown. Mirrors Taiga's `FuzzyDate`.
///
/// Ordering follows Taiga: components compare lexicographically (year, month, day) and an
/// unknown (0) component sorts *after* any known one, so undated items sort last.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FuzzyDate {
    #[serde(default)]
    pub year: u16,
    #[serde(default)]
    pub month: u8,
    #[serde(default)]
    pub day: u8,
}

fn cmp_part(a: u32, b: u32) -> Ordering {
    if a == b {
        Ordering::Equal
    } else if a == 0 {
        Ordering::Greater
    } else if b == 0 {
        Ordering::Less
    } else {
        a.cmp(&b)
    }
}

impl Ord for FuzzyDate {
    fn cmp(&self, other: &Self) -> Ordering {
        cmp_part(self.year.into(), other.year.into())
            .then_with(|| cmp_part(self.month.into(), other.month.into()))
            .then_with(|| cmp_part(self.day.into(), other.day.into()))
    }
}

impl PartialOrd for FuzzyDate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

pub fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(y) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`].
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// "Today" in Japan (Asia/Tokyo, UTC+9, no DST) for the given unix time.
pub fn jst_today(now_unix: i64) -> FuzzyDate {
    FuzzyDate::from_days((now_unix + 9 * 3600).div_euclid(86_400))
}

/// "Today" in UTC.
pub fn utc_today(now_unix: i64) -> FuzzyDate {
    FuzzyDate::from_days(now_unix.div_euclid(86_400))
}

/// "Today" for a clock `utc_offset_secs` east of UTC (the user's local date, which is what
/// "started/finished today" means).
pub fn local_today(now_unix: i64, utc_offset_secs: i32) -> FuzzyDate {
    utc_today(now_unix + i64::from(utc_offset_secs))
}

impl FuzzyDate {
    pub const EMPTY: FuzzyDate = FuzzyDate {
        year: 0,
        month: 0,
        day: 0,
    };

    pub const fn new(year: u16, month: u8, day: u8) -> Self {
        Self { year, month, day }
    }

    /// Complete date from days since the unix epoch.
    pub fn from_days(days: i64) -> Self {
        let (y, m, d) = civil_from_days(days);
        Self {
            year: y.clamp(0, u16::MAX as i64) as u16,
            month: m as u8,
            day: d as u8,
        }
    }

    /// True when no part is known.
    pub fn is_empty(&self) -> bool {
        self.year == 0 && self.month == 0 && self.day == 0
    }

    /// True when year, month and day are all known (Taiga's `operator bool`).
    pub fn is_complete(&self) -> bool {
        self.year != 0 && self.month != 0 && self.day != 0
    }

    /// Days since the unix epoch, if complete and a real calendar date.
    pub fn to_days(&self) -> Option<i64> {
        if !self.is_complete() {
            return None;
        }
        let (y, m, d) = (self.year as i64, self.month as u32, self.day as u32);
        if !(1..=12).contains(&m) || d > days_in_month(y, m) {
            return None;
        }
        Some(days_from_civil(y, m, d))
    }

    /// `self - other` in days, if both are complete.
    pub fn days_since(&self, other: &FuzzyDate) -> Option<i64> {
        Some(self.to_days()? - other.to_days()?)
    }

    /// Parse `YYYY-MM-DD` (parts may be `00`). Anything shorter than 10 chars gives an empty date.
    pub fn parse(s: &str) -> Self {
        let Some(head) = s.get(..10) else {
            return Self::EMPTY;
        };
        let (y, m, d) = (head.get(..4), head.get(5..7), head.get(8..10));
        match (y, m, d) {
            (Some(y), Some(m), Some(d)) => Self {
                year: y.parse().unwrap_or(0),
                month: m.parse().unwrap_or(0),
                day: d.parse().unwrap_or(0),
            },
            _ => Self::EMPTY,
        }
    }

    /// `YYYY-MM-DD` with `00` for unknown parts (Taiga DB format).
    pub fn to_iso(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// Optional parts for an AniList `FuzzyDateInput` (`None` = send null/0 to clear).
    pub fn to_parts(&self) -> (Option<u16>, Option<u8>, Option<u8>) {
        let f = |v: u32| if v == 0 { None } else { Some(v) };
        (
            f(self.year.into()).map(|v| v as u16),
            f(self.month.into()).map(|v| v as u8),
            f(self.day.into()).map(|v| v as u8),
        )
    }

    /// Human display: "5 Feb 2024", "Feb 2024", "2024"; `placeholder` when nothing is known.
    ///
    /// A day without a month is not displayable, so it is dropped.
    pub fn display(&self, placeholder: &str) -> String {
        if self.year == 0 {
            return placeholder.to_owned();
        }
        let month = MONTHS.get((self.month as usize).wrapping_sub(1));
        match (month, self.day) {
            (Some(m), 0) => format!("{m} {}", self.year),
            (Some(m), d) => format!("{d} {m} {}", self.year),
            (None, _) => self.year.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_roundtrip() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        for d in [-800_000, -1, 0, 1, 19_000, 20_000, 60_000] {
            let (y, m, dd) = civil_from_days(d);
            assert_eq!(days_from_civil(y, m, dd), d);
        }
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
    }

    #[test]
    fn jst_rolls_over_at_15_utc() {
        // 2024-01-31 14:59:59 UTC is still Jan 31 in Tokyo; 15:00:00 is Feb 1.
        let base = days_from_civil(2024, 1, 31) * 86_400;
        assert_eq!(
            jst_today(base + 14 * 3600 + 3599),
            FuzzyDate::new(2024, 1, 31)
        );
        assert_eq!(jst_today(base + 15 * 3600), FuzzyDate::new(2024, 2, 1));
        assert_eq!(utc_today(base + 15 * 3600), FuzzyDate::new(2024, 1, 31));
        // 23:30 UTC on 31 Jan is already 1 Feb in Amsterdam (UTC+1), still 31 Jan in New York.
        let late = base + 23 * 3600 + 1800;
        assert_eq!(local_today(late, 3600), FuzzyDate::new(2024, 2, 1));
        assert_eq!(local_today(late, -5 * 3600), FuzzyDate::new(2024, 1, 31));
    }

    #[test]
    fn ordering_unknown_is_last() {
        let a = FuzzyDate::new(2020, 5, 1);
        let b = FuzzyDate::new(2020, 5, 0);
        let c = FuzzyDate::new(2020, 0, 0);
        let d = FuzzyDate::EMPTY;
        let mut v = vec![d, c, b, a, FuzzyDate::new(2019, 12, 31)];
        v.sort();
        assert_eq!(v, vec![FuzzyDate::new(2019, 12, 31), a, b, c, d]);
        assert!(a < FuzzyDate::new(2020, 5, 2));
    }

    #[test]
    fn parse_and_iso() {
        let d = FuzzyDate::parse("2024-02-00");
        assert_eq!(d, FuzzyDate::new(2024, 2, 0));
        assert_eq!(d.to_iso(), "2024-02-00");
        assert!(FuzzyDate::parse("2024").is_empty());
        assert!(FuzzyDate::parse("").is_empty());
        assert!(FuzzyDate::parse("é024-02-01").year == 0);
    }

    #[test]
    fn to_days_validates() {
        assert_eq!(FuzzyDate::new(2024, 2, 30).to_days(), None);
        assert_eq!(FuzzyDate::new(2023, 2, 29).to_days(), None);
        assert!(FuzzyDate::new(2024, 2, 29).to_days().is_some());
        assert_eq!(FuzzyDate::new(2024, 3, 0).to_days(), None);
        assert_eq!(
            FuzzyDate::new(2024, 3, 1).days_since(&FuzzyDate::new(2024, 2, 1)),
            Some(29)
        );
    }

    #[test]
    fn display_partial() {
        assert_eq!(FuzzyDate::new(2024, 2, 5).display("-"), "5 Feb 2024");
        assert_eq!(FuzzyDate::new(2024, 2, 0).display("-"), "Feb 2024");
        assert_eq!(FuzzyDate::new(2024, 0, 0).display("-"), "2024");
        assert_eq!(FuzzyDate::new(2024, 0, 9).display("-"), "2024");
        assert_eq!(FuzzyDate::EMPTY.display("-"), "-");
        assert_eq!(FuzzyDate::new(2024, 13, 1).display("-"), "2024");
    }

    #[test]
    fn parts() {
        assert_eq!(
            FuzzyDate::new(2024, 0, 0).to_parts(),
            (Some(2024), None, None)
        );
    }
}
