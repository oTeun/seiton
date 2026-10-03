// Port of habari v0.1.12 (https://github.com/5rahim/habari), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Season/episode extraction helpers (port of `parser_helper.go`).

use regex::Regex;
use std::sync::LazyLock;

use crate::utils::atoi;

static SEASON_EPISODE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(s?)([0-9]+)(e|x|ep|ova|oad|sp)(([0-9]+)('|([vV][0-9]{1,2}))?)$")
        .expect("valid regex")
});

static SEASON_PART_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(s?)([0-9]+)(p)(([0-9]+)('|([vV][0-9]{1,2}))?)$").expect("valid regex")
});

/// Splits e.g. `S01E02v2` into (`01`, `E`, `02v2`).
pub(crate) fn extract_season_and_episode(input: &str) -> Option<(&str, &str, &str)> {
    extract(&SEASON_EPISODE_RE, input)
}

/// Splits e.g. `S01P02` into (`01`, `P`, `02`).
pub(crate) fn extract_season_and_part(input: &str) -> Option<(&str, &str, &str)> {
    extract(&SEASON_PART_RE, input)
}

fn extract<'a>(re: &Regex, input: &'a str) -> Option<(&'a str, &'a str, &'a str)> {
    let caps = re.captures(input)?;
    let season = caps.get(2)?.as_str().trim();
    let separator = caps.get(3)?.as_str().trim();
    let number = caps.get(4)?.as_str().trim();

    // Make sure numbers are zero-padded to avoid capturing strings like "1x3"
    if separator.eq_ignore_ascii_case("x") {
        let n = atoi(number).unwrap_or(0);
        if season == "0" && n > 500 {
            // avoid 0x539
            return None;
        }
        if n < 10 && !number.starts_with('0') {
            return None;
        }
    }
    Some((season, separator, number))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn season_and_episode() {
        let tests = [
            ("S1E2", Some(("1", "E", "2"))),
            ("S01E02", Some(("01", "E", "02"))),
            ("S01E02v2", Some(("01", "E", "02v2"))),
            ("s2e3", Some(("2", "e", "3"))),
            ("03x04", Some(("03", "x", "04"))),
            ("1x04", Some(("1", "x", "04"))),
            ("abc", None),
            ("3x4", None),
            ("0x539", None),
        ];
        for (input, want) in tests {
            assert_eq!(extract_season_and_episode(input), want, "{input}");
        }
    }

    #[test]
    fn season_and_part() {
        assert_eq!(extract_season_and_part("S02P03"), Some(("02", "P", "03")));
        assert_eq!(extract_season_and_part("S02E03"), None);
    }
}
