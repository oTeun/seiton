// Port of habari v0.1.12 (https://github.com/5rahim/habari), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Ports of habari's `parser_*_test.go` tables (title, release group, episode, season,
//! keywords).

use crate::keyword::KeywordCategory as KC;
use crate::metadata::MetadataCategory as MC;
use crate::parser::Parser;

fn run(input: &str) -> Parser<'_> {
    let mut p = Parser::new(input);
    p.parse();
    p
}

/// Values of the tokens with metadata category `cat`, in order.
fn values(p: &Parser<'_>, cat: MC) -> Vec<String> {
    p.toks
        .find_with_metadata_category(cat)
        .into_iter()
        .map(|id| p.toks.at(id).value.clone())
        .collect()
}

/// habari's `assertMetadataExists`: `[""]` means "no token".
fn assert_exists(input: &str, cat: MC, expected: &[&str]) {
    let p = run(input);
    let got = values(&p, cat);
    if expected == [""] {
        assert!(got.is_empty(), "{input}: expected no {cat:?}, got {got:?}");
    } else {
        assert_eq!(got, expected, "{input} ({cat:?})");
    }
}

fn assert_absent(input: &str, cat: MC) {
    let p = run(input);
    let got = values(&p, cat);
    assert!(got.is_empty(), "{input}: expected no {cat:?}, got {got:?}");
}

#[test]
fn keyword_groups() {
    let tests = [
        ("BLU RAY 1080P", "BLU RAY", KC::Source),
        ("BLU-RAY 1080P", "BLU-RAY", KC::Source),
        ("TV RIP 1080P", "TV RIP", KC::Source),
        ("10 bits 1080P", "10 bits", KC::VideoTerm),
        ("10-bit 1080P", "10-bit", KC::VideoTerm),
    ];
    for (input, expected_value, cat) in tests {
        let mut p = Parser::new(input);
        let id = p.toks.v[0].id;
        assert!(p.identify_keyword(id, true), "{input}");
        let t = p.toks.at(id);
        assert_eq!(t.value, expected_value);
        assert!(t.is_keyword_category(cat), "{input}: {:?}", t.kw_category);
        println!("{}", p.toks.s_print());
    }
}

#[test]
fn standalone_keywords() {
    let tests = [("BLURAY 1080P", KC::Source), ("60FPS 1080P", KC::VideoTerm)];
    for (input, cat) in tests {
        let mut p = Parser::new(input);
        let id = p.toks.v[0].id;
        assert!(p.identify_keyword(id, true), "{input}");
        assert_eq!(p.toks.at(id).kw_category, cat, "{input}");
    }
}

#[test]
fn title() {
    let tests = [
        ("Jujutsu Kaisen Season 01 - 01-13", "Jujutsu Kaisen"),
        ("Bleach 225", "Bleach"),
        (
            "[Conclave-Mendoi]_Mobile_Suit_Gundam_00_S2_-_01v2_[1280x720_H.264_AAC][4863FBE8].mkv",
            "Mobile Suit Gundam 00",
        ),
        ("NieR:Automata Ver1.1a - 01", "NieR:Automata Ver1.1a"),
        ("[SubsPlease] Sousou no Frieren - 14", "Sousou no Frieren"),
        (
            "[SubsPlease] Sousou no Frieren - 14 (480p) [6EB72DA5].mkv",
            "Sousou no Frieren",
        ),
        (
            "[SubsPlease] Sousou no Frieren - 14 480p [6EB72DA5].mkv",
            "Sousou no Frieren",
        ),
        (
            "[SubsPlease] Yuzuki-san Chi no Yonkyoudai - 10 (1080p) [6A9D6EE5].mkv",
            "Yuzuki-san Chi no Yonkyoudai",
        ),
        (
            "[chibi-Doki] Seikon no Qwaser - 13v0 (Uncensored Director's Cut) [988DB090].mkv",
            "Seikon no Qwaser",
        ),
        (
            "[Juuni.Kokki]-(Les.12.Royaumes)-[Ep.24]-[x264+OGG]-[JAP+FR+Sub.FR]-[Chap]-[AzF].mkv",
            "Les 12 Royaumes",
        ),
        (
            "[Taka]_Fullmetal_Alchemist_(2009)_04_[720p][40F2A957].mp4",
            "Fullmetal Alchemist",
        ),
        (
            "[FuktLogik][Sayonara_Zetsubou_Sensei][01][DVDRip][x264_AC3].mkv",
            "Sayonara Zetsubou Sensei",
        ),
        (
            "[Mobile Suit Gundam Seed Destiny HD REMASTER][07][Big5][720p][AVC_AAC][encoded by SEED].mp4",
            "Mobile Suit Gundam Seed Destiny",
        ),
        (
            "[52wy][SlamDunk][001][Jpn_Chs_Cht][x264_aac][DVDRip][7FE2C873].mkv",
            "SlamDunk",
        ),
        (
            "[Hatsuyuki] Dragon Ball Kai (2014) - 002 (100) [1280x720][DD66AFB7].mkv",
            "Dragon Ball Kai",
        ),
        (
            "[Coalgirls]_White_Album_1-13_(1280×720_Blu-Ray_FLAC)",
            "White Album",
        ),
        (
            "[Seanime]_One_Piece_800-994_(1280×720_Blu-Ray_FLAC)",
            "One Piece",
        ),
        (
            "Code_Geass_R2_TV_[20_of_25]_[ru_jp]_[HDTV]_[Varies_&_Cuba77_&_AnimeReactor_RU].mkv",
            "Code Geass R2 TV",
        ),
        (
            "[Urusai]_Bokura_Ga_Ita_01_[DVD_h264_AC3]_[BFCE1627][Fixed].mkv",
            "Bokura Ga Ita",
        ),
        (
            "SPY x FAMILY S02E09 The Hand That Connects to the Future 1080p NF WEB-DL AAC2.0 H 264-VARYG",
            "SPY x FAMILY",
        ),
        (
            "[Jumonji-Giri]_[Shinsen-Subs][ASF]_D.C.II_Da_Capo_II_Ep01_(a1fc58a7).mkv",
            "D.C.II Da Capo II",
        ),
        (
            "[Hakugetsu&Speed&MGRT][Dragon_Ball_Z_Battle_of_Gods][BDRIP][BIG5][1280x720].mp4",
            "Dragon Ball Z Battle of Gods",
        ),
        (
            "[Hakugetsu&MGRT][Evangelion 3.0 You Can (Not) Redo][480P][V0].mp4",
            "Evangelion 3.0 You Can (Not) Redo",
        ),
        (
            "Violet.Evergarden.The.Movie.1080p.Dual.Audio.BDRip.10.bits.DD.x265-EMBER",
            "Violet Evergarden The Movie",
        ),
        (
            "【MMZYSUB】★【Golden Time】[24（END）][GB][720P_MP4]",
            "Golden Time",
        ),
    ];
    for (input, expected) in tests {
        assert_exists(input, MC::Title, &[expected]);
    }
}

#[test]
fn release_group() {
    let tests = [
        ("Jujutsu Kaisen Season 01 - 01-13", ""),
        ("Bleach 225", ""),
        (
            "[Conclave-Mendoi]_Mobile_Suit_Gundam_00_S2_-_01v2_[1280x720_H.264_AAC][4863FBE8].mkv",
            "Conclave-Mendoi",
        ),
        ("NieR:Automata Ver1.1a - 01", ""),
        ("[SubsPlease] Sousou no Frieren - 14", "SubsPlease"),
        (
            "[SubsPlease] Sousou no Frieren - 14 (480p) [6EB72DA5].mkv",
            "SubsPlease",
        ),
        (
            "[SubsPlease] Yuzuki-san Chi no Yonkyoudai - 10 (1080p) [6A9D6EE5].mkv",
            "SubsPlease",
        ),
        (
            "[chibi-Doki] Seikon no Qwaser - 13v0 (Uncensored Director's Cut) [988DB090].mkv",
            "chibi-Doki",
        ),
        (
            "[Juuni.Kokki]-(Les.12.Royaumes)-[Ep.24]-[x264+OGG]-[JAP+FR+Sub.FR]-[Chap]-[AzF].mkv",
            "Juuni Kokki",
        ),
        (
            "[Taka]_Fullmetal_Alchemist_(2009)_04_[720p][40F2A957].mp4",
            "Taka",
        ),
        (
            "[FuktLogik][Sayonara_Zetsubou_Sensei][01][DVDRip][x264_AC3].mkv",
            "FuktLogik",
        ),
        (
            "[Mobile Suit Gundam Seed Destiny HD REMASTER][07][Big5][720p][AVC_AAC][encoded by SEED].mp4",
            "encoded by SEED",
        ),
        (
            "[52wy][SlamDunk][001][Jpn_Chs_Cht][x264_aac][DVDRip][7FE2C873].mkv",
            "52wy",
        ),
        (
            "[Hatsuyuki] Dragon Ball Kai (2014) - 002 (100) [1280x720][DD66AFB7].mkv",
            "Hatsuyuki",
        ),
        (
            "[Coalgirls]_White_Album_1-13_(1280×720_Blu-Ray_FLAC)",
            "Coalgirls",
        ),
        (
            "[Seanime]_One_Piece_800-994_(1280×720_Blu-Ray_FLAC)",
            "Seanime",
        ),
        (
            "Code_Geass_R2_TV_[20_of_25]_[ru_jp]_[HDTV]_[Varies_&_Cuba77_&_AnimeReactor_RU].mkv",
            "Varies & Cuba77 & AnimeReactor RU",
        ),
        (
            "[Urusai]_Bokura_Ga_Ita_01_[DVD_h264_AC3]_[BFCE1627][Fixed].mkv",
            "Urusai",
        ),
        (
            "SPY x FAMILY S02E09 The Hand That Connects to the Future 1080p NF WEB-DL AAC2.0 H 264-VARYG",
            "VARYG",
        ),
        (
            "[Jumonji-Giri]_[Shinsen-Subs][ASF]_D.C.II_Da_Capo_II_Ep01_(a1fc58a7).mkv",
            "Jumonji-Giri Shinsen-Subs",
        ),
        (
            "[Hakugetsu&Speed&MGRT][Dragon_Ball_Z_Battle_of_Gods][BDRIP][BIG5][1280x720].mp4",
            "Hakugetsu&Speed&MGRT",
        ),
        (
            "[Hakugetsu&MGRT][Evangelion 3.0 You Can (Not) Redo][480P][V0].mp4",
            "Hakugetsu&MGRT",
        ),
        (
            "Violet.Evergarden.The.Movie.1080p.Dual.Audio.BDRip.10.bits.DD.x265-EMBER",
            "EMBER",
        ),
        (
            "【MMZYSUB】★【Golden Time】[24（END）][GB][720P_MP4]",
            "MMZYSUB",
        ),
    ];
    for (input, expected) in tests {
        assert_exists(input, MC::ReleaseGroup, &[expected]);
    }
}

#[test]
fn episodes() {
    let tests: &[(&str, &[&str])] = &[
        ("Jujutsu Kaisen Season 01 - 01-13", &["01", "13"]),
        ("Bleach 225", &["225"]),
        (
            "[Conclave-Mendoi]_Mobile_Suit_Gundam_00_S2_-_01v2_[1280x720_H.264_AAC][4863FBE8].mkv",
            &["01v2"],
        ),
        ("NieR:Automata Ver1.1a - 01", &["01"]),
        ("NieR:Automata Ver1.1a - Ep01", &["01"]),
        ("[SubsPlease] Sousou no Frieren - 14", &["14"]),
        (
            "[SubsPlease] Sousou no Frieren - 14 (480p) [6EB72DA5].mkv",
            &["14"],
        ),
        (
            "[SubsPlease] Sousou no Frieren - 14 480p 10 [6EB72DA5].mkv",
            &["14"],
        ),
        (
            "[SubsPlease] Yuzuki-san Chi no Yonkyoudai - 10 (1080p) [6A9D6EE5].mkv",
            &["10"],
        ),
        (
            "[chibi-Doki] Seikon no Qwaser - 13v0 (Uncensored Director's Cut) [988DB090].mkv",
            &["13v0"],
        ),
        (
            "[Juuni.Kokki]-(Les.12.Royaumes)-[Ep.24]-[x264+OGG]-[JAP+FR+Sub.FR]-[Chap]-[AzF].mkv",
            &["24"],
        ),
        (
            "[Taka]_Fullmetal_Alchemist_(2009)_04_[720p][40F2A957].mp4",
            &["04"],
        ),
        (
            "[FuktLogik][Sayonara_Zetsubou_Sensei][01][DVDRip][x264_AC3].mkv",
            &["01"],
        ),
        (
            "[Mobile Suit Gundam Seed Destiny HD REMASTER][07][Big5][720p][AVC_AAC][encoded by SEED].mp4",
            &["07"],
        ),
        (
            "[Mobile Suit Gundam Seed Destiny HD REMASTER][12][Big5][720p][AVC_AAC][encoded by SEED].mp4",
            &["12"],
        ),
        (
            "[52wy][SlamDunk][001][Jpn_Chs_Cht][x264_aac][DVDRip][7FE2C873].mkv",
            &["001"],
        ),
        (
            "[Hatsuyuki] Dragon Ball Kai (2014) - 002 (100) [1280x720][DD66AFB7].mkv",
            &["002"],
        ),
        (
            "[Coalgirls]_White_Album_1-13_(1280×720_Blu-Ray_FLAC)",
            &["1", "13"],
        ),
        (
            "[Seanime]_One_Piece_800-994_(1280×720_Blu-Ray_FLAC)",
            &["800", "994"],
        ),
        (
            "Code_Geass_R2_TV_[20_of_25]_[ru_jp]_[HDTV]_[Varies_&_Cuba77_&_AnimeReactor_RU].mkv",
            &["20"],
        ),
        (
            "【MMZYSUB】★【Golden Time】[24（END）][GB][720P_MP4]",
            &["24"],
        ),
        (
            "[Trix] Shingeki no Kyojin - S04E29-31 (Part 3) [Multi Subs] (1080p AV1 E-AC3)",
            &["29", "31"],
        ),
    ];
    for (input, expected) in tests {
        assert_exists(input, MC::EpisodeNumber, expected);
    }
}

#[test]
fn other_episodes() {
    let tests: &[(&str, &[&str])] = &[
        ("[Seanime] Jujutsu Kaisen SP1.mkv", &["1"]),
        ("[Seanime] Jujutsu Kaisen SP 1.5.mkv", &["1.5"]),
        ("[Seanime] Jujutsu Kaisen SP1.5.mkv", &["1.5"]),
        ("[Seanime] Jujutsu Kaisen SP 1.mkv", &["1"]),
        ("[Seanime] Jujutsu Kaisen OVA 01.mkv", &["01"]),
        ("[Seanime] Jujutsu Kaisen OVA1.mkv", &["1"]),
        ("[Seanime] Jujutsu Kaisen NCED1.mkv", &["1"]),
        ("[Seanime] Jujutsu Kaisen Movie 1.mkv", &["1"]),
        ("[Seanime] Jujutsu Kaisen Movies 1 ~ 3.mkv", &["1", "3"]),
    ];
    for (input, expected) in tests {
        assert_exists(input, MC::OtherEpisodeNumber, expected);
    }
}

#[test]
fn season_and_episode() {
    type Case<'a> = (&'a str, Option<&'a [&'a str]>, Option<&'a [&'a str]>);
    let tests: &[Case<'_>] = &[
        // Single season
        (
            "[Seanime] Jujutsu Kaisen 2nd Season - 20 [720p][AV1 10bit][AAC][Multi-Sub] (Weekly).mkv",
            Some(&["2"]),
            Some(&["20"]),
        ),
        (
            "[Seanime] Jujutsu Kaisen Season 01.mkv",
            Some(&["01"]),
            None,
        ),
        ("[Seanime] Jujutsu Kaisen S1.mkv", Some(&["1"]), None),
        (
            "[Seanime] Jujutsu Kaisen 1st Season.mkv",
            Some(&["1"]),
            None,
        ),
        (
            "[Seanime] Jujutsu Kaisen First Season.mkv",
            Some(&["1"]),
            None,
        ),
        ("[Seanime] Jujutsu Kaisen S01v2.mkv", Some(&["01v2"]), None),
        ("Jujutsu Kaisen 2nd Season", Some(&["2"]), None),
        ("Jujutsu Kaisen Season 01", Some(&["01"]), None),
        ("Jujutsu Kaisen S1", Some(&["1"]), None),
        ("Jujutsu Kaisen 1st Season", Some(&["1"]), None),
        ("Jujutsu Kaisen First Season", Some(&["1"]), None),
        ("Jujutsu Kaisen S01v2", Some(&["01v2"]), None),
        // Season 1 Episode 2
        (
            "[Seanime] S01E02 - An episode.mkv",
            Some(&["01"]),
            Some(&["02"]),
        ),
        (
            "[Seanime] S01EP02 - An episode.mkv",
            Some(&["01"]),
            Some(&["02"]),
        ),
        (
            "[Seanime] Jujutsu Kaisen 01x02.mkv",
            Some(&["01"]),
            Some(&["02"]),
        ),
        (
            "[Seanime] Jujutsu Kaisen S01E02.mkv",
            Some(&["01"]),
            Some(&["02"]),
        ),
        (
            "[Seanime] Jujutsu Kaisen S1- 02.mkv",
            Some(&["1"]),
            Some(&["02"]),
        ),
        (
            "[Seanime] Jujutsu Kaisen S1-02.mkv",
            Some(&["1"]),
            Some(&["02"]),
        ),
        (
            "[Seanime] Jujutsu Kaisen S1 - 02.mkv",
            Some(&["1"]),
            Some(&["02"]),
        ),
        (
            "[Seanime] Jujutsu Kaisen Season 01 - 02.mkv",
            Some(&["01"]),
            Some(&["02"]),
        ),
        (
            "[Seanime] Jujutsu Kaisen S1 - 02.5.mkv",
            Some(&["1"]),
            Some(&["02.5"]),
        ),
        (
            "[Seanime] Jujutsu Kaisen Season 01 - 12.mkv",
            Some(&["01"]),
            Some(&["12"]),
        ),
        // Season 1 to 3
        (
            "[Seanime] Jujutsu Kaisen Seasons 1 ~ 3.mkv",
            Some(&["1", "3"]),
            None,
        ),
        (
            "[Seanime] Jujutsu Kaisen Seasons 01-03.mkv",
            Some(&["01", "03"]),
            None,
        ),
        (
            "[Seanime] Jujutsu Kaisen Season 01-03.mkv",
            Some(&["01", "03"]),
            None,
        ),
        (
            "[Seanime] Jujutsu Kaisen S01-03.mkv",
            Some(&["01", "03"]),
            None,
        ),
        ("[Seanime] Jujutsu Kaisen S1-3.mkv", Some(&["1", "3"]), None),
        // Multiple seasons
        (
            "[Seanime] Jujutsu Kaisen S1 + S2 + S3.mkv",
            Some(&["1", "2", "3"]),
            None,
        ),
    ];
    for (input, seasons, episodes) in tests {
        match seasons {
            Some(s) => assert_exists(input, MC::Season, s),
            None => assert_absent(input, MC::Season),
        }
        match episodes {
            Some(e) => assert_exists(input, MC::EpisodeNumber, e),
            None => assert_absent(input, MC::EpisodeNumber),
        }
    }
}

#[test]
fn part() {
    assert_exists(
        "[Judas] Spy x Family (Season 1 Part 2) [1080p][HEVC x265 10bit][Dual-Audio][Multi-Subs] (Batch)",
        MC::Part,
        &["2"],
    );
}

#[test]
fn episode_alt() {
    let input = "[Seanime] Jujutsu Kaisen 2nd Season - 01 (14) [720p][AV1 10bit][AAC][Multi-Sub] (Weekly).mkv";
    assert_exists(input, MC::EpisodeNumberAlt, &["14"]);
    assert_exists(input, MC::EpisodeNumber, &["01"]);
}

#[test]
fn clean_number() {
    use crate::clean_number;
    let cases = [
        ("01", ("01", "")),
        ("01v2", ("01", "2")),
        ("01V3", ("01", "3")),
        ("05'", ("05", "2")),
        ("03b", ("03", "b")),
        ("1.5", ("1.5", "")),
    ];
    for (input, (n, v)) in cases {
        assert_eq!(
            clean_number(input),
            (n.to_string(), v.to_string()),
            "{input}"
        );
    }
}
