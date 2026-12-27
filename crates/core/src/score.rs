//! AniList score formats. Internally scores are always 0-100 (`0` = no score).

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ScoreFormat {
    #[default]
    #[serde(rename = "POINT_100")]
    Point100,
    #[serde(rename = "POINT_10_DECIMAL")]
    Point10Decimal,
    #[serde(rename = "POINT_10")]
    Point10,
    #[serde(rename = "POINT_5")]
    Point5,
    #[serde(rename = "POINT_3")]
    Point3,
}
crate::enums::str_enum!(ScoreFormat {
    Point100 => "POINT_100", Point10Decimal => "POINT_10_DECIMAL", Point10 => "POINT_10",
    Point5 => "POINT_5", Point3 => "POINT_3",
});

const STARS: [&str; 6] = ["☆☆☆☆☆", "★☆☆☆☆", "★★☆☆☆", "★★★☆☆", "★★★★☆", "★★★★★"];
const SMILEYS: [&str; 4] = ["No score", ":(", ":|", ":)"];

impl ScoreFormat {
    /// Parse, falling back to POINT_100 (Taiga's default) for unknown values.
    pub fn parse_or_default(s: &str) -> Self {
        Self::from_anilist(s).unwrap_or_default()
    }

    /// Selectable values `(internal 0-100, label)` for a combo/stepper (Taiga's rating lists).
    pub fn steps(self) -> Vec<(u8, String)> {
        match self {
            Self::Point100 | Self::Point10Decimal => std::iter::once(0)
                .chain((10..=100).step_by(5))
                .map(|v| (v, self.format(v)))
                .collect(),
            Self::Point10 => (0..=100).step_by(10).map(|v| (v, self.format(v))).collect(),
            Self::Point5 => [0u8, 10, 30, 50, 70, 90]
                .into_iter()
                .map(|v| (v, self.format(v)))
                .collect(),
            Self::Point3 => [0u8, 35, 60, 85]
                .into_iter()
                .map(|v| (v, self.format(v)))
                .collect(),
        }
    }

    /// The picker rows for an entry scored `current`: `(internal 0-100, label, selected)`.
    /// The selected row is the one that reads like `current` (75 is "★★★★☆", whose step is
    /// 70). A score between the steps (87, or 8.7) gets a row of its own, so the picker always
    /// shows the score the entry has. `None` (entries with different scores) selects nothing.
    pub fn choices(self, current: Option<u8>) -> Vec<(u8, String, bool)> {
        let same = |v: u8| {
            current.is_some_and(|c| (v == 0) == (c == 0) && self.format(v) == self.format(c))
        };
        let mut rows: Vec<_> = self
            .steps()
            .into_iter()
            .map(|(v, label)| (v, label, same(v)))
            .collect();
        if let Some(c) = current
            && !rows.iter().any(|(_, _, selected)| *selected)
        {
            let at = rows.partition_point(|(v, _, _)| *v < c);
            rows.insert(at, (c, self.format(c), true));
        }
        rows
    }

    /// The range to type a score in, for the systems with more scores than [`steps`](Self::steps)
    /// lists. `None` where every score has a row.
    pub fn typed_range(self) -> Option<&'static str> {
        match self {
            Self::Point100 => Some("0\u{2013}100"),
            Self::Point10Decimal => Some("0\u{2013}10"),
            _ => None,
        }
    }

    /// The short form for a cover badge, `None` without a score: the star count as a digit
    /// ("4"), otherwise as [`format`](Self::format).
    pub fn badge(self, score: u8) -> Option<String> {
        if score == 0 {
            return None;
        }
        let text = self.format(score);
        Some(match self {
            Self::Point5 => text.chars().filter(|c| *c == '★').count().to_string(),
            _ => text,
        })
    }

    /// Format an internal 0-100 score (Taiga `formatRating`, integer arithmetic included:
    /// POINT_10 truncates, so 75 shows as "7").
    pub fn format(self, score: u8) -> String {
        let v = score.min(100) as u32;
        match self {
            Self::Point100 => v.to_string(),
            Self::Point10Decimal => format!("{:.1}", v as f64 / 10.0),
            Self::Point10 => (v / 10).to_string(),
            Self::Point5 => {
                let n = match v {
                    0 => 0,
                    1..=29 => 1,
                    30..=49 => 2,
                    50..=69 => 3,
                    70..=89 => 4,
                    _ => 5,
                };
                STARS[n].to_owned()
            }
            Self::Point3 => {
                let n = match v {
                    0 => 0,
                    1..=35 => 1,
                    36..=60 => 2,
                    _ => 3,
                };
                SMILEYS[n].to_owned()
            }
        }
    }

    /// Like [`format`](Self::format) but returns `placeholder` for "no score" (0).
    pub fn format_or(self, score: u8, placeholder: &str) -> String {
        if score == 0 {
            placeholder.to_owned()
        } else {
            self.format(score)
        }
    }

    /// Snap an arbitrary 0-100 value to what this format can represent.
    pub fn snap(self, score: u8) -> u8 {
        let score = score.min(100);
        match self {
            Self::Point100 | Self::Point10Decimal => score,
            _ => self
                .steps()
                .into_iter()
                .map(|(v, _)| v)
                .min_by_key(|v| (v.abs_diff(score), *v))
                .unwrap_or(0),
        }
    }

    /// Next selectable value above/below (for spinbox arrows); `delta` is in steps of the format's
    /// granularity (1 point for POINT_100, 0.1 for the decimal format, otherwise the list).
    pub fn step(self, score: u8, delta: i32) -> u8 {
        match self {
            Self::Point100 | Self::Point10Decimal => (score as i32 + delta).clamp(0, 100) as u8,
            _ => {
                let steps = self.steps();
                let cur = steps
                    .iter()
                    .position(|(v, _)| *v == self.snap(score))
                    .unwrap_or(0);
                let idx = (cur as i32 + delta).clamp(0, steps.len() as i32 - 1) as usize;
                steps[idx].0
            }
        }
    }

    /// Parse user text typed in this format's scale into an internal 0-100 score.
    /// Returns `None` if unparsable or out of range. Values are snapped to the format. The
    /// decimal separator is a point or a comma.
    pub fn parse(self, input: &str) -> Option<u8> {
        let s = input.trim();
        if s.is_empty() {
            return Some(0);
        }
        let raw: f64 = s.replace(',', ".").parse().ok()?;
        if !raw.is_finite() || raw < 0.0 {
            return None;
        }
        let internal = match self {
            Self::Point100 => raw,
            Self::Point10Decimal | Self::Point10 => raw * 10.0,
            Self::Point5 => {
                if raw > 5.0 || raw.fract() != 0.0 {
                    return None;
                }
                return Some([0u8, 10, 30, 50, 70, 90][raw as usize]);
            }
            Self::Point3 => {
                if raw > 3.0 || raw.fract() != 0.0 {
                    return None;
                }
                return Some([0u8, 35, 60, 85][raw as usize]);
            }
        };
        // 0 clears the score, so a score that only rounds to it is not one.
        if internal > 100.0 || (raw > 0.0 && internal.round() == 0.0) {
            return None;
        }
        Some(self.snap(internal.round() as u8))
    }

    /// Ctrl+0..9 shortcut (0 clears): the digit is the score in tens, or the number of stars
    /// or the smiley on the short scales, where higher digits give the top score.
    pub fn score_from_digit(self, digit: u8) -> Option<u8> {
        if digit > 9 {
            return None;
        }
        match self {
            Self::Point5 => self.parse(&digit.min(5).to_string()),
            Self::Point3 => self.parse(&digit.min(3).to_string()),
            _ => Some(digit * 10),
        }
    }
}

/// Community/mean score (0-100) as shown in the "Average" column: "75%". `placeholder` if none.
pub fn format_average(score: Option<u8>, placeholder: &str) -> String {
    match score {
        Some(s) if s > 0 => format!("{s}%"),
        _ => placeholder.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ScoreFormat::*;

    #[test]
    fn formatting_matches_taiga() {
        assert_eq!(Point100.format(85), "85");
        assert_eq!(Point10Decimal.format(75), "7.5");
        assert_eq!(Point10Decimal.format(100), "10.0");
        assert_eq!(Point10.format(75), "7"); // truncation, as in Taiga
        assert_eq!(Point10.format(100), "10");
        assert_eq!(Point5.format(0), "☆☆☆☆☆");
        assert_eq!(Point5.format(29), "★☆☆☆☆");
        assert_eq!(Point5.format(30), "★★☆☆☆");
        assert_eq!(Point5.format(89), "★★★★☆");
        assert_eq!(Point5.format(90), "★★★★★");
        assert_eq!(Point3.format(0), "No score");
        assert_eq!(Point3.format(35), ":(");
        assert_eq!(Point3.format(36), ":|");
        assert_eq!(Point3.format(60), ":|");
        assert_eq!(Point3.format(61), ":)");
        assert_eq!(Point100.format(250), "100");
        assert_eq!(Point100.format_or(0, "-"), "-");
    }

    #[test]
    fn steps() {
        let s = Point100.steps();
        assert_eq!(s.len(), 20);
        assert_eq!(s[0], (0, "0".into()));
        assert_eq!(s[1], (10, "10".into()));
        assert_eq!(s[19], (100, "100".into()));
        assert_eq!(Point10Decimal.steps()[2], (15, "1.5".into()));
        assert_eq!(Point10.steps().len(), 11);
        assert_eq!(Point5.steps().len(), 6);
        assert_eq!(Point3.steps()[1], (35, ":(".into()));
    }

    #[test]
    fn snapping_and_stepping() {
        assert_eq!(Point5.snap(20), 10); // tie 10/30 -> lower
        assert_eq!(Point5.snap(44), 50);
        assert_eq!(Point3.snap(70), 60);
        assert_eq!(Point10.snap(74), 70);
        assert_eq!(Point100.snap(77), 77);
        assert_eq!(Point100.step(100, 1), 100);
        assert_eq!(Point100.step(0, -1), 0);
        assert_eq!(Point100.step(50, 1), 51);
        assert_eq!(Point10.step(70, 1), 80);
        assert_eq!(Point5.step(0, -1), 0);
        assert_eq!(Point5.step(90, 5), 90);
        assert_eq!(Point3.step(35, 1), 60);
        assert_eq!(Point10Decimal.step(70, 1), 71);
    }

    #[test]
    fn parsing() {
        assert_eq!(Point100.parse("85"), Some(85));
        assert_eq!(Point100.parse("101"), None);
        assert_eq!(Point100.parse("0.4"), None);
        assert_eq!(Point100.parse(""), Some(0));
        assert_eq!(Point100.parse("abc"), None);
        assert_eq!(Point100.parse("-1"), None);
        assert_eq!(Point10Decimal.parse("7.5"), Some(75));
        assert_eq!(Point10Decimal.parse("8,7"), Some(87));
        assert_eq!(Point10Decimal.parse("10.1"), None);
        assert_eq!(Point10.parse("7"), Some(70));
        assert_eq!(Point10.parse("11"), None);
        assert_eq!(Point5.parse("4"), Some(70));
        assert_eq!(Point5.parse("6"), None);
        assert_eq!(Point5.parse("2.5"), None);
        assert_eq!(Point3.parse("3"), Some(85));
        assert_eq!(Point3.parse("0"), Some(0));
        assert_eq!(Point100.parse("NaN"), None);
    }

    /// Every score of every system can be picked from the list or typed.
    #[test]
    fn every_score_can_be_entered() {
        for f in [Point100, Point10Decimal, Point10, Point5, Point3] {
            let listed: Vec<String> = f.steps().into_iter().map(|(_, label)| label).collect();
            for v in 0..=100 {
                let label = f.format(v);
                if f.typed_range().is_some() {
                    assert_eq!(f.parse(&label), Some(v), "{f:?} {label}");
                } else {
                    assert!(listed.contains(&label), "{f:?} {label}");
                }
            }
        }
    }

    #[test]
    fn digit_shortcut() {
        assert_eq!(Point100.score_from_digit(7), Some(70));
        assert_eq!(Point100.score_from_digit(0), Some(0));
        assert_eq!(Point5.score_from_digit(9), Some(90));
        assert_eq!(Point3.score_from_digit(8), Some(85));
        assert_eq!(Point100.score_from_digit(10), None);
        // The short scales count stars and smileys; no digit but 0 clears.
        assert_eq!(Point5.score_from_digit(4), Some(70));
        assert_eq!(Point3.score_from_digit(1), Some(35));
        assert_eq!(Point3.score_from_digit(2), Some(60));
        for f in [Point100, Point10Decimal, Point10, Point5, Point3] {
            assert_eq!(f.score_from_digit(0), Some(0));
            assert!((1..=9).all(|d| f.score_from_digit(d) > Some(0)));
        }
    }

    #[test]
    fn choices_always_show_the_current_score() {
        let selected = |f: ScoreFormat, c: u8| -> Vec<(u8, String)> {
            f.choices(Some(c))
                .into_iter()
                .filter(|(_, _, s)| *s)
                .map(|(v, l, _)| (v, l))
                .collect()
        };
        for f in [Point100, Point10Decimal, Point10, Point5, Point3] {
            for c in 0..=100 {
                let s = selected(f, c);
                assert_eq!(s.len(), 1, "{f:?} {c}");
                assert_eq!(s[0].1, f.format(c));
            }
            assert!(f.choices(None).iter().all(|(_, _, s)| !s));
            assert!(f.choices(Some(87)).is_sorted_by_key(|(v, _, _)| *v));
        }
        // Between the steps: a row of its own.
        assert_eq!(selected(Point100, 87), [(87, "87".into())]);
        assert_eq!(selected(Point10Decimal, 87), [(87, "8.7".into())]);
        // Scored on another scale: the step that reads the same.
        assert_eq!(selected(Point5, 75), [(70, "★★★★☆".into())]);
        assert_eq!(Point5.choices(Some(75)).len(), 6);
        assert_eq!(selected(Point3, 100), [(85, ":)".into())]);
    }

    #[test]
    fn badges() {
        for f in [Point100, Point10Decimal, Point10, Point5, Point3] {
            assert_eq!(f.badge(0), None);
        }
        assert_eq!(Point100.badge(100).as_deref(), Some("100"));
        assert_eq!(Point10Decimal.badge(85).as_deref(), Some("8.5"));
        assert_eq!(Point10.badge(80).as_deref(), Some("8"));
        assert_eq!(Point5.badge(70).as_deref(), Some("4"));
        assert_eq!(Point3.badge(85).as_deref(), Some(":)"));
    }

    #[test]
    fn misc() {
        assert_eq!(ScoreFormat::parse_or_default("bogus"), Point100);
        assert_eq!(ScoreFormat::parse_or_default("POINT_5"), Point5);
        assert_eq!(
            serde_json::to_string(&Point10Decimal).unwrap(),
            "\"POINT_10_DECIMAL\""
        );
        assert_eq!(format_average(Some(75), "-"), "75%");
        assert_eq!(format_average(None, "-"), "-");
        assert_eq!(format_average(Some(0), "-"), "-");
    }
}
