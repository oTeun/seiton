//! Seasons with shifted months (Taiga/AniList style: Winter = Dec-Feb, December belongs to the
//! next year's Winter).

use crate::date::{FuzzyDate, days_in_month};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SeasonName {
    Winter,
    Spring,
    Summer,
    Fall,
}
crate::enums::str_enum!(SeasonName {
    Winter => "WINTER", Spring => "SPRING", Summer => "SUMMER", Fall => "FALL",
});

impl SeasonName {
    /// Season containing a calendar month (1-12).
    pub fn from_month(month: u8) -> Option<Self> {
        match month {
            12 | 1 | 2 => Some(Self::Winter),
            3..=5 => Some(Self::Spring),
            6..=8 => Some(Self::Summer),
            9..=11 => Some(Self::Fall),
            _ => None,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Winter => Self::Spring,
            Self::Spring => Self::Summer,
            Self::Summer => Self::Fall,
            Self::Fall => Self::Winter,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::Winter => Self::Fall,
            Self::Spring => Self::Winter,
            Self::Summer => Self::Spring,
            Self::Fall => Self::Summer,
        }
    }

    /// First and last month (calendar numbers) of the season.
    pub const fn months(self) -> (u8, u8) {
        match self {
            Self::Winter => (12, 2),
            Self::Spring => (3, 5),
            Self::Summer => (6, 8),
            Self::Fall => (9, 11),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Winter => "Winter",
            Self::Spring => "Spring",
            Self::Summer => "Summer",
            Self::Fall => "Fall",
        }
    }
}

/// A (possibly partial) season. `year == 0` means unknown year.
///
/// Ordering: unknown year or unknown name sorts as the future (after everything known).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Season {
    pub name: Option<SeasonName>,
    pub year: u16,
}

impl Season {
    pub const UNKNOWN: Season = Season {
        name: None,
        year: 0,
    };

    pub const fn new(name: SeasonName, year: u16) -> Self {
        Self {
            name: Some(name),
            year,
        }
    }

    /// Season a date falls in; December counts towards next year's Winter.
    pub fn from_date(date: &FuzzyDate) -> Self {
        let name = SeasonName::from_month(date.month);
        let mut year = date.year;
        if year != 0 && date.month == 12 {
            year += 1;
        }
        Self { name, year }
    }

    pub fn has_name(&self) -> bool {
        self.name.is_some()
    }

    pub fn has_year(&self) -> bool {
        self.year != 0
    }

    /// Both name and year are known.
    pub fn is_known(&self) -> bool {
        self.has_name() && self.has_year()
    }

    /// First and last day of the season, if known. Winter 2024 = 2023-12-01 ..= 2024-02-29.
    pub fn date_range(&self) -> Option<(FuzzyDate, FuzzyDate)> {
        if !self.is_known() {
            return None;
        }
        let name = self.name?;
        let (first_m, last_m) = name.months();
        let first_year = if name == SeasonName::Winter {
            self.year - 1
        } else {
            self.year
        };
        let last_day = days_in_month(self.year.into(), last_m.into()) as u8;
        Some((
            FuzzyDate::new(first_year, first_m, 1),
            FuzzyDate::new(self.year, last_m, last_day),
        ))
    }

    /// Following season (Fall -> Winter of the next year). Unknown name stays unknown.
    pub fn next(self) -> Self {
        match self.name {
            None => self,
            Some(n) => {
                let n2 = n.next();
                let year = if n2 == SeasonName::Winter && self.year != 0 {
                    self.year + 1
                } else {
                    self.year
                };
                Self {
                    name: Some(n2),
                    year,
                }
            }
        }
    }

    /// Previous season (Winter -> Fall of the previous year).
    pub fn prev(self) -> Self {
        match self.name {
            None => self,
            Some(n) => {
                let n2 = n.prev();
                let year = if n2 == SeasonName::Fall && self.year > 1 {
                    self.year - 1
                } else {
                    self.year
                };
                Self {
                    name: Some(n2),
                    year,
                }
            }
        }
    }
}

impl Ord for Season {
    fn cmp(&self, other: &Self) -> Ordering {
        if self.year != other.year {
            if self.year == 0 {
                return Ordering::Greater;
            }
            if other.year == 0 {
                return Ordering::Less;
            }
            return self.year.cmp(&other.year);
        }
        match (self.name, other.name) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => a.cmp(&b),
        }
    }
}

impl PartialOrd for Season {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn december_is_next_years_winter() {
        let s = Season::from_date(&FuzzyDate::new(2018, 12, 15));
        assert_eq!(s, Season::new(SeasonName::Winter, 2019));
        assert_eq!(
            Season::from_date(&FuzzyDate::new(2019, 1, 3)),
            Season::new(SeasonName::Winter, 2019)
        );
        assert_eq!(
            Season::from_date(&FuzzyDate::new(2019, 5, 31)),
            Season::new(SeasonName::Spring, 2019)
        );
        assert_eq!(
            Season::from_date(&FuzzyDate::new(2019, 11, 30)),
            Season::new(SeasonName::Fall, 2019)
        );
        // partial dates
        assert_eq!(
            Season::from_date(&FuzzyDate::new(2019, 0, 0)),
            Season {
                name: None,
                year: 2019
            }
        );
        assert_eq!(Season::from_date(&FuzzyDate::EMPTY), Season::UNKNOWN);
        assert_eq!(
            Season::from_date(&FuzzyDate::new(0, 7, 0)),
            Season {
                name: Some(SeasonName::Summer),
                year: 0
            }
        );
    }

    #[test]
    fn date_ranges() {
        let (a, b) = Season::new(SeasonName::Winter, 2024).date_range().unwrap();
        assert_eq!(
            (a, b),
            (FuzzyDate::new(2023, 12, 1), FuzzyDate::new(2024, 2, 29))
        );
        let (_, b) = Season::new(SeasonName::Winter, 2023).date_range().unwrap();
        assert_eq!(b, FuzzyDate::new(2023, 2, 28));
        let (a, b) = Season::new(SeasonName::Summer, 2024).date_range().unwrap();
        assert_eq!(
            (a, b),
            (FuzzyDate::new(2024, 6, 1), FuzzyDate::new(2024, 8, 31))
        );
        let (_, b) = Season::new(SeasonName::Fall, 2024).date_range().unwrap();
        assert_eq!(b, FuzzyDate::new(2024, 11, 30));
        assert!(Season::UNKNOWN.date_range().is_none());
        assert!(
            Season {
                name: Some(SeasonName::Fall),
                year: 0
            }
            .date_range()
            .is_none()
        );
    }

    #[test]
    fn next_prev_wrap_years() {
        let fall = Season::new(SeasonName::Fall, 2024);
        assert_eq!(fall.next(), Season::new(SeasonName::Winter, 2025));
        assert_eq!(fall.next().prev(), fall);
        assert_eq!(
            Season::new(SeasonName::Winter, 2024).prev(),
            Season::new(SeasonName::Fall, 2023)
        );
        assert_eq!(
            Season::new(SeasonName::Spring, 2024).next(),
            Season::new(SeasonName::Summer, 2024)
        );
        assert_eq!(Season::UNKNOWN.next(), Season::UNKNOWN);
    }

    #[test]
    fn unknown_sorts_as_future() {
        let mut v = vec![
            Season::UNKNOWN,
            Season {
                name: None,
                year: 2020,
            },
            Season::new(SeasonName::Fall, 2020),
            Season::new(SeasonName::Winter, 2021),
            Season::new(SeasonName::Winter, 2020),
            Season {
                name: Some(SeasonName::Winter),
                year: 0,
            },
        ];
        v.sort();
        assert_eq!(v[0], Season::new(SeasonName::Winter, 2020));
        assert_eq!(v[1], Season::new(SeasonName::Fall, 2020));
        assert_eq!(
            v[2],
            Season {
                name: None,
                year: 2020
            }
        );
        assert_eq!(v[3], Season::new(SeasonName::Winter, 2021));
        assert_eq!(
            v[4],
            Season {
                name: Some(SeasonName::Winter),
                year: 0
            }
        );
        assert_eq!(v[5], Season::UNKNOWN);
    }

    #[test]
    fn anilist_strings() {
        assert_eq!(SeasonName::from_anilist("FALL"), Some(SeasonName::Fall));
        assert_eq!(SeasonName::Winter.as_str(), "WINTER");
        assert_eq!(SeasonName::from_month(0), None);
    }
}
