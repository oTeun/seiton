//! What a release name says about itself: the season, part and number in it, next to the matcher
//! (7.3). The matcher finds the cached anime a name is closest to, so a season that is not
//! cached goes unnoticed: with only the first season there, "Frieren S2 - 05" is that. Pure.

use crate::examine::is_invalid_anime_type;
use crate::model::ParsedRelease;
use crate::search::{SearchMedia, base_title, before_subtitle, is_episode, squeezed};
use crate::util::levenshtein_ci;
use seiton_matching::{extract_part_number, extract_season_number};
use std::collections::HashSet;

/// What the name says about the episode asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Says {
    /// It is that one; the range is in the anime's own numbers.
    Episode((u32, u32)),
    /// It can be, or one of another season.
    Unsure,
    /// It is something else.
    Other,
    /// Nothing against what the matcher finds.
    Nothing,
}

/// Words in a title that say nothing about which season it is.
const PLAIN: &[&str] = &[
    "part",
    "cour",
    "arc",
    "batch",
    "complete",
    "dual",
    "multi",
    "audio",
    "dub",
    "dubbed",
    "sub",
    "subbed",
    "vostfr",
    "subfrench",
    "raw",
    "remastered",
];
/// Words for something other than the episodes of a show.
const EXTRA: &[&str] = &[
    "movie", "film", "ova", "oav", "oad", "ona", "special", "specials", "sp", "pv", "recap",
];

/// How a name's title reads next to the titles of the anime.
struct Title {
    /// Every piece of it is a title of the show.
    known: bool,
    /// It is a title only this season has.
    own: bool,
    /// It has a word that none of the titles has.
    strange: bool,
}

/// An anime's titles, ready to compare many names with.
pub struct Names<'a> {
    media: &'a SearchMedia,
    /// 0: a later season whose titles have no number.
    season: u32,
    part: u32,
    /// [`squeezed`] titles of this season, and those the show has besides.
    own: Vec<String>,
    others: Vec<String>,
    words: HashSet<String>,
}

/// How far `s` is from the nearest of `titles`, when that is a slip of the pen at most.
fn distance(s: &str, titles: &[String]) -> Option<usize> {
    let d = titles.iter().map(|t| levenshtein_ci(s, t)).min()?;
    (d <= s.len() / 12).then_some(d)
}

/// Whether `p` is about something that has no episode number of the show.
fn is_extra(p: &ParsedRelease, media: &SearchMedia) -> bool {
    let titles = media.all_titles().join(" ").to_lowercase();
    let word_in = |text: &str, word: &str| {
        text.split(|c: char| !c.is_alphanumeric())
            .any(|w| w.eq_ignore_ascii_case(word))
    };
    p.anime_type.iter().any(|t| is_invalid_anime_type(t))
        || EXTRA.iter().any(|w| {
            !word_in(&titles, w)
                && (word_in(&p.title, w) || p.anime_type.iter().any(|t| t.eq_ignore_ascii_case(w)))
        })
}

impl<'a> Names<'a> {
    pub fn of(media: &'a SearchMedia) -> Self {
        let season = match media.season() {
            0 | 1 if media.prequel => 0,
            0 => 1,
            n => n,
        };
        let titles = media.all_titles();
        let short = titles.iter().filter_map(|t| before_subtitle(t));
        let others: Vec<&str> = media
            .earlier
            .iter()
            .map(String::as_str)
            .chain(short.filter(|_| season > 1))
            .collect();
        let squeeze = |t: &str| Some(squeezed(t)).filter(|t| !t.is_empty());
        Names {
            media,
            season,
            part: media.part().max(1),
            own: titles.iter().filter_map(|t| squeeze(t)).collect(),
            others: others.iter().filter_map(|t| squeeze(t)).collect(),
            words: titles
                .iter()
                .map(String::as_str)
                .chain(others)
                .flat_map(|t| {
                    let words = base_title(t);
                    words.split(' ').map(str::to_string).collect::<Vec<_>>()
                })
                .collect(),
        }
    }

    fn title(&self, title: &str) -> Title {
        let (own, others) = (&self.own, &self.others);
        let titles = || own.iter().chain(others);
        let is_title = |s: &str| {
            distance(s, own).is_some()
                || distance(s, others).is_some()
                // "Attack on Titan Shingeki no Kyojin".
                || titles().any(|t| {
                    let rest = s.strip_prefix(t.as_str());
                    rest.is_some_and(|rest| titles().any(|t| t == rest))
                })
        };
        let only_here = |s: &str| match (distance(s, own), distance(s, others)) {
            (Some(a), Some(b)) => a < b,
            (a, _) => a.is_some(),
        };
        // Written apart or together, or a slip in one word.
        let has = |word: &str| {
            titles().any(|t| t.contains(word))
                || (word.len() >= 5 && self.words.iter().any(|w| levenshtein_ci(word, w) <= 1))
        };
        let pieces: Vec<String> = title
            .split(['(', ')', '|', '/', '[', ']'])
            .map(base_title)
            .filter(|p| !p.is_empty())
            .collect();
        let joined: Vec<String> = pieces.iter().map(|p| p.replace(' ', "")).collect();
        Title {
            known: !joined.is_empty() && joined.iter().all(|p| is_title(p)),
            own: joined.iter().any(|p| only_here(p)),
            strange: pieces.iter().flat_map(|p| p.split(' ')).any(|w| {
                w.len() > 1
                    && !w.starts_with(|c: char| c.is_ascii_digit())
                    && !PLAIN.contains(&w)
                    && !has(w)
            }),
        }
    }

    /// What the name `p` says about episode `wanted` (0 = any).
    pub fn says(&self, p: &ParsedRelease, wanted: u32) -> Says {
        let (media, season, part) = (self.media, self.season, self.part);
        if is_extra(p, media) || media.is_movie() {
            return Says::Nothing;
        }
        let title = self.title(&p.title);
        // "Bleach Season 17 - Thousand-Year Blood War" was read as episode 17 of "Bleach Season".
        // "The Final Season - 17" is one.
        let lower = p.title.to_lowercase();
        let rest = ["season", "part", "cour"]
            .iter()
            .find_map(|w| lower.strip_suffix(w));
        if let Some(rest) = rest.map(str::trim_end)
            && !["final", "last"].iter().any(|w| rest.ends_with(w))
            && self.title(rest).known
        {
            return Says::Unsure;
        }

        let mut seasons = p.season_numbers.clone();
        if seasons.is_empty() {
            seasons.extend(u32::try_from(extract_season_number(&p.title)).ok());
        }
        seasons.retain(|s| *s > 0);
        let said_part = p.part_numbers.first().copied();
        let said_part = said_part.or_else(|| u32::try_from(extract_part_number(&p.title)).ok());
        let other_part = said_part.is_some_and(|s| s != part);

        let range = p.episode_range();
        let one = !p.episode_numbers.is_empty() && range.0.abs_diff(range.1) <= 1;
        let several = !p.episode_numbers.is_empty() && !one;
        // The range when number `n` of the name is the episode asked for.
        let at = |n: u32| {
            let own = |e: u32| (e + wanted).saturating_sub(n).max(1);
            (wanted > 0 && one && is_episode(range, n)).then(|| (own(range.0), own(range.1)))
        };
        let absolute = Some(media.absolute_season_offset)
            .filter(|o| *o > 0 && wanted > 0)
            .map(|o| o + wanted);
        // "S3 - 05 (54)": the number through all seasons stands next to it.
        let by_absolute = absolute.and_then(|n| {
            let beside = one && p.episode_alt.contains(&n);
            at(n).or(beside.then_some((wanted, wanted)))
        });
        let by_tvdb = media
            .tvdb_episode
            .and_then(|(s, e)| seasons.contains(&s).then(|| at(e)).flatten());
        let tvdb_season = media.tvdb_episode.map_or(0, |(s, _)| s);

        let found = if seasons.is_empty() {
            if season == 1 || title.own {
                if other_part {
                    return Says::Other;
                }
                by_absolute.or(at(wanted))
            } else if by_absolute.is_some() {
                by_absolute
            } else if several {
                None
            } else if p.episode_numbers.is_empty() {
                return if title.known {
                    Says::Unsure
                } else {
                    Says::Nothing
                };
            } else if wanted == 0 {
                let absolute = media.absolute_season_offset;
                return if absolute > 0 && range.0 > absolute {
                    Says::Nothing
                } else {
                    Says::Unsure
                };
            } else if at(wanted).is_some() {
                // Without a season it is the first one's, as a rule.
                return Says::Unsure;
            } else {
                None
            }
        } else if season > 0 && seasons.contains(&season) {
            if other_part {
                return Says::Other;
            }
            let through = by_absolute.or(by_tvdb.filter(|_| {
                // Past the end of this part, or a later part: TVDB goes on counting.
                let past = u32::try_from(media.episode_count).is_ok_and(|c| range.1 > c);
                past || part > 1
            }));
            if through.is_none() && part > 1 && said_part.is_none() && at(wanted).is_some() {
                // "S3 - 05" is of the first part, unless the sites count it differently.
                return if media.tvdb_episode.is_some_and(|(_, e)| e != wanted) {
                    Says::Other
                } else {
                    Says::Unsure
                };
            }
            through.or(at(wanted))
        } else if by_tvdb.is_some() {
            by_tvdb
        } else if season == 1 && tvdb_season > 1 && at(wanted).is_some() {
            // One show here, many seasons on TVDB: "One Piece S14E1120".
            at(wanted)
        } else if seasons.contains(&1) && by_absolute.is_some() {
            by_absolute
        } else if season == 0 && title.own {
            at(wanted)
        } else if season == 0 || (seasons.contains(&1) && !media.prequel) {
            return Says::Unsure;
        } else {
            return Says::Other;
        };
        if title.strange && media.has_related {
            return Says::Unsure;
        }
        match found {
            Some(range) if title.known => Says::Episode(range),
            // It names the show and one other episode.
            None if title.known && one && wanted > 0 => Says::Other,
            _ => Says::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Says::*;

    fn media(romaji: &str, english: &str) -> SearchMedia {
        SearchMedia {
            romaji_title: romaji.into(),
            english_title: Some(english.to_string()).filter(|t| !t.is_empty()),
            episode_count: 12,
            ..Default::default()
        }
    }

    /// A season that has one before it.
    fn later(romaji: &str, english: &str, earlier: &[&str], offset: u32) -> SearchMedia {
        SearchMedia {
            earlier: earlier.iter().map(|t| t.to_string()).collect(),
            prequel: true,
            has_related: true,
            absolute_season_offset: offset,
            ..media(romaji, english)
        }
    }

    fn asked(media: &SearchMedia, wanted: u32, name: &str) -> Says {
        Names::of(media).says(&ParsedRelease::parse(name), wanted)
    }

    const ONE: Says = Episode((12, 12));

    /// AniList names a second season in all these ways.
    #[test]
    fn a_second_season_whatever_it_is_called() {
        for (romaji, english) in [
            ("Aoashi 2nd Season", ""),
            ("Aoashi Season 2", ""),
            ("Aoashi II", ""),
            ("Aoashi 2", ""),
            ("Aoashi Second Season", ""),
            ("Aoashi S2", ""),
            ("Aoashi: Tokyo City", "Aoashi Season 2"),
        ] {
            let m = later(romaji, english, &["Aoashi", "Ao Ashi"], 24);
            let says = |name: &str| asked(&m, 12, name);
            for name in [
                "Aoashi S02E12 Premonition of Complete 1080p NF WEB-DL AAC2.0 H.264-VARYG (Aoashi 2nd Season, Multi-Subs)",
                "[AnoZu] Aoashi S02E12 1080p CR WEB-DL AAC 2.0 H.264 | Ao Ashi Season 2",
                "[SubsPlease] Ao Ashi S2 - 12 (1080p) [D3FD6543].mkv",
                "[SubsPlease] Ao Ashi S2 - 12v2 (1080p) [D3FD6543].mkv",
                "[Erai-raws] Ao Ashi Season 2 - 12 [1080p CR WEB-DL AVC AAC][MultiSub][B95A6696]",
                "[Erai-raws] Aoashi 2nd Season - 12 [1080p]",
                "[X] Aoashi Second Season - 12 [1080p]",
                "[X] Aoashi II - 12 [1080p]",
                "[X] Aoashi 2 - 12 [1080p]",
                "Ao Ashi S2E12 1080p WEB H264-SENPAI",
                // Numbered through.
                "[X] Aoashi - 36 [1080p]",
                "[X] Aoashi S01E36 [1080p]",
                "[X] Aoashi S2 - 36 [1080p]",
            ] {
                assert_eq!(says(name), ONE, "{romaji}: {name}");
            }
            // The first season's, or not to be told from it.
            assert_eq!(says("[SubsPlease] Aoashi - 12 (1080p)"), Unsure, "{romaji}");
            for name in [
                "[X] Aoashi S01E12 [1080p]",
                "[X] Aoashi Season 1 - 12 [1080p]",
                "[X] Aoashi S3 - 12 [1080p]",
                "[X] Aoashi III - 12 [1080p]",
                "[X] Aoashi S02E11 [1080p]",
                "[X] Aoashi - 11 [1080p]",
            ] {
                assert_eq!(says(name), Other, "{romaji}: {name}");
            }
        }
    }

    /// The first season must not take the second one's, even when nothing else is known of it.
    #[test]
    fn a_later_season_is_not_the_first() {
        let mut m = media("Sousou no Frieren", "Frieren: Beyond Journey's End");
        m.episode_count = 28;
        for related in [false, true] {
            m.has_related = related;
            for name in [
                "[SubsPlease] Sousou no Frieren - 12 (1080p) [8E3F8FA5].mkv",
                "[Yameii] Frieren - Beyond Journey's End - S01E12 [English Dub] [CR WEB-DL 1080p]",
                "[Anime Time] Frieren Beyond Journeys End (Sousou no Frieren) - S01E12 [1080p]",
                "Frieren Beyond Journeys End S01E12 A Real Hero 1080p NF WEB-DL AAC2.0 H.264-VARYG (Sousou no Frieren, Multi-Subs)",
            ] {
                assert_eq!(asked(&m, 12, name), ONE, "{name}");
            }
            for name in [
                "[SubsPlease] Sousou no Frieren S2 - 12 (1080p) [6AAEC79A].mkv",
                "[Erai-raws] Sousou no Frieren 2nd Season - 12 [1080p]",
                "[X] Sousou no Frieren II - 12 [1080p]",
                "[ToonsHub] Frieren Beyond Journeys End S02E12 1080p CR WEB-DL (Sousou no Frieren)",
                "[X] Sousou no Frieren Part 2 - 12 [1080p]",
            ] {
                assert_eq!(asked(&m, 12, name), Other, "{name}");
                assert_eq!(asked(&m, 0, name), Other, "{name}");
            }
        }
    }

    /// The number of a season that stands where one of an episode does.
    #[test]
    fn a_batch_of_a_season_is_not_an_episode() {
        let earlier = [
            "BLEACH: Sennen Kessen-hen",
            "BLEACH: Thousand-Year Blood War",
            "BLEACH",
        ];
        let mut m = later(
            "BLEACH: Sennen Kessen-hen - Ketsubetsu-tan",
            "",
            &earlier,
            13,
        );
        m.tvdb_episode = Some((17, 17));
        for name in [
            "[Anime Time] Bleach: Thousand-Year Blood War (Cour 3) (2023) [1080p] (Bleach Season 17 - Bleach Sennen Kessen hen) [Batch]",
            "[Anime Time] Bleach: Thousand-Year Blood War (Season 1) (Part 01) (2022) [1080p] Bleach Season 17 - Bleach Sennen Kessen hen [Batch]",
        ] {
            assert_eq!(asked(&m, 4, name), Unsure, "{name}");
        }
        let four = Episode((4, 4));
        assert_eq!(
            asked(&m, 4, "[ASW] Bleach Thousand-Year Blood War - 17 [1080p]"),
            four
        );
        let last = media(
            "Shingeki no Kyojin: The Final Season",
            "Attack on Titan Final Season",
        );
        let name = "[SubsPlease] Shingeki no Kyojin - The Final Season - 12 (1080p)";
        assert_eq!(asked(&last, 12, name), ONE);
    }

    /// Two parts of one season.
    #[test]
    fn a_split_season() {
        let mut m = later(
            "Shingeki no Kyojin Season 3 Part 2",
            "Attack on Titan Season 3 Part 2",
            &[
                "Shingeki no Kyojin Season 3",
                "Shingeki no Kyojin",
                "Attack on Titan",
            ],
            49,
        );
        m.episode_count = 10;
        m.tvdb_episode = Some((3, 17));
        let five = Episode((5, 5));
        for name in [
            "[BakedFish] Shingeki no Kyojin 3rd Season: Part 2 - 05 [720p][AAC].mp4",
            "[HorribleSubs] Shingeki no Kyojin S3 - 54 [1080p].mkv",
            "[LostYears] Attack on Titan S03E17 (54) (WEB 1080p Hi10 AAC) [Dual Audio] (Shingeki no Kyojin)",
            "Attack.on.Titan.Shingeki.no.Kyojin.S03E17.E54.Multi.Sub.1080p.x264-Rapta",
            "[X] Shingeki no Kyojin - 54 [1080p]",
        ] {
            assert_eq!(asked(&m, 5, name), five, "{name}");
        }
        // Episode 5 of the part before.
        let first = "[X] Shingeki no Kyojin S3 - 05 [1080p]";
        assert_eq!(asked(&m, 5, first), Other);
        let final_season = "[Erai-raws] Shingeki no Kyojin - The Final Season Part 2 - 05 [720p]";
        assert_eq!(asked(&m, 5, final_season), Unsure);
        m.tvdb_episode = None;
        assert_eq!(asked(&m, 5, first), Unsure);
        // And from the other side.
        let part_1 = later(
            "Shingeki no Kyojin Season 3",
            "",
            &["Shingeki no Kyojin"],
            37,
        );
        assert_eq!(asked(&part_1, 5, first), five);
        let part_2 = "[X] Shingeki no Kyojin 3rd Season: Part 2 - 05 [1080p]";
        assert_eq!(asked(&part_1, 5, part_2), Other);
    }

    /// Seasons told apart by a subtitle.
    #[test]
    fn a_season_without_a_number() {
        let mut m = later(
            "BLEACH: Sennen Kessen-hen - Ketsubetsu-tan",
            "BLEACH: Thousand-Year Blood War - The Separation",
            &[
                "BLEACH: Sennen Kessen-hen",
                "BLEACH: Thousand-Year Blood War",
            ],
            13,
        );
        m.tvdb_episode = Some((17, 17));
        let four = Episode((4, 4));
        for name in [
            "[Erai-raws] Bleach - Sennen Kessen Hen - Ketsubetsu Tan - 04 [1080p]",
            "[X] Bleach Thousand-Year Blood War S17E17 [1080p]",
            "[X] Bleach Thousand-Year Blood War - 17 [1080p]",
        ] {
            assert_eq!(asked(&m, 4, name), four, "{name}");
        }
        for name in [
            "[Erai-raws] Bleach: Sennen Kessen Hen - Kashin Tan - 04 [1080p]",
            "[ASW] Bleach Thousand-Year Blood War - 04 [1080p HEVC x265 10Bit][AAC]",
            "[X] BLEACH: Thousand-Year Blood War S02E04 [1080p]",
        ] {
            assert_eq!(asked(&m, 4, name), Unsure, "{name}");
        }
    }

    #[test]
    fn a_long_runner_has_the_seasons_of_tvdb() {
        let mut m = media("ONE PIECE", "ONE PIECE");
        m.episode_count = -1;
        m.tvdb_episode = Some((22, 32));
        for name in [
            "[SubsPlease] One Piece - 1120 (1080p) [6F174D8A].mkv",
            "[ToonsHub] One Piece S01E1120 2160p B-Global WEB-DL AAC2.0 H.264 (Multi-Subs)",
            "[ToonsHub] One Piece S14E1120 1080p CR WEB-DL AAC2.0 H.264 (English-Sub)",
            "[X] One Piece S22E32 [1080p]",
        ] {
            assert_eq!(asked(&m, 1120, name), Episode((1120, 1120)), "{name}");
        }
        assert_eq!(asked(&m, 1120, "[X] One Piece - 1119 [1080p]"), Other);
        m.tvdb_episode = Some((1, 5));
        assert_eq!(asked(&m, 5, "[X] One Piece S02E05 [1080p]"), Other);
    }

    #[test]
    fn what_a_name_does_not_settle_is_left_to_the_matcher() {
        let mut m = media("Aoashi", "");
        // Two at once, and more than that.
        assert_eq!(asked(&m, 5, "[A] Aoashi - 04-05 [1080p]"), Episode((4, 5)));
        assert_eq!(asked(&m, 5, "[A] Aoashi - 01-12 [1080p]"), Nothing);
        // Nothing of the show's episodes.
        for name in [
            "[A] Aoashi OVA - 05 [1080p]",
            "[A] Aoashi Movie - 05",
            "[A] Aoashi - NCOP5",
            "[A] Zzyzx Quux - 05",
        ] {
            assert!(matches!(asked(&m, 5, name), Nothing), "{name}");
        }
        // A word of its own is another show only when there are such shows.
        let brother = "[A] Aoashi Brotherhood - 05 [1080p]";
        assert_eq!(asked(&m, 5, brother), Nothing);
        m.has_related = true;
        assert_eq!(asked(&m, 5, brother), Unsure);
        assert_eq!(asked(&m, 0, "[A] Aoashi - 05"), Nothing);
    }
}
