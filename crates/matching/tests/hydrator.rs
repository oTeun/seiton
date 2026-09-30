//! Seanime `scanner/hydrator_test.go` (TestFileHydrator_HydrateMetadata) and
//! `media_tree_analysis_test.go` (TestMediaTreeAnalysis) against fixture data.
//!
//! Seanime's tests used its private Animap server; these use AniZip, the provider Seiton ships.

mod common;

use common::{DATA, files};
use seiton_core::AnimeId;
use seiton_matching::{EpisodeData, FileKind, Hydrator, Matcher, MediaTreeAnalysis, identify};

struct Case {
    name: &'static str,
    paths: &'static [&'static str],
    expected: u32,
    kind: FileKind,
    /// Expected episode per path (not asserted by Seanime; added here).
    episodes: &'static [i32],
}

const CASES: &[Case] = &[
    Case {
        name: "86 Part 2 absolute numbers move to part 2",
        paths: &[
            "E:/Anime/[SubsPlease] 86 - Eighty Six (01-23) (1080p) [Batch]/[SubsPlease] 86 - Eighty Six - 20v2 (1080p) [30072859].mkv",
            "E:/Anime/[SubsPlease] 86 - Eighty Six (01-23) (1080p) [Batch]/[SubsPlease] 86 - Eighty Six - 21v2 (1080p) [4B1616A5].mkv",
            "E:/Anime/[SubsPlease] 86 - Eighty Six (01-23) (1080p) [Batch]/[SubsPlease] 86 - Eighty Six - 22v2 (1080p) [58BF43B4].mkv",
            "E:/Anime/[SubsPlease] 86 - Eighty Six (01-23) (1080p) [Batch]/[SubsPlease] 86 - Eighty Six - 23v2 - Never-Ending (1080p) [D94B4894].mkv",
        ],
        expected: 131586,
        kind: FileKind::Main,
        episodes: &[9, 10, 11, 12],
    },
    Case {
        name: "Danmachi S04P02 E12 (part-relative, first episode of part 2)",
        paths: &[
            "E:/Anime/Danmachi S04P02 1080p Dual Audio BDRip 10 bits DD x265-EMBER/S04E12-Amphisbaena A Song of Despair [080E734C].mkv",
        ],
        expected: 155211,
        kind: FileKind::Main,
        episodes: &[1],
    },
    Case {
        name: "Danmachi S04P02 E22 (part-relative, last episode of part 2)",
        paths: &[
            "E:/Anime/Danmachi S04P02 1080p Dual Audio BDRip 10 bits DD x265-EMBER/S04E22-Amphisbaena A Song of Despair [080E734C].mkv",
        ],
        expected: 155211,
        kind: FileKind::Main,
        episodes: &[11],
    },
    Case {
        name: "Muri ja Nakatta (AniDB 1 main episode, AniList 5)",
        paths: &[
            "E:/Anime/Watashi ga Koibito ni Nareru Wake Naijan, Murimuri! (※Muri ja Nakatta! ) Next Shine!/Theres.No.Freaking.Way.Ill.Be.Your.Lover.Unless.S01E13.1080p.AMZN.WEB-DL.JPN.DDP2.0.H.264.MSubs-ToonsHub.mkv",
            "E:/Anime/Watashi ga Koibito ni Nareru Wake Naijan, Murimuri! (※Muri ja Nakatta! ) Next Shine!/Theres.No.Freaking.Way.Ill.Be.Your.Lover.Unless.S01E14.1080p.AMZN.WEB-DL.JPN.DDP2.0.H.264.MSubs-ToonsHub.mkv",
        ],
        expected: 199112,
        kind: FileKind::Main,
        episodes: &[],
    },
    Case {
        name: "Revue Starlight movie as S00E05",
        paths: &[
            "E:/Anime/Shoujo Kageki Revue Starlight/[neoHEVC] Revue Starlight [Season 1 + Specials + Movie] [BD 1080p x265 HEVC AAC] [Dual Audio]/Specials/Revue Starlight - S00E05 - (S1M1 - Movie).mkv",
        ],
        expected: 113024,
        kind: FileKind::Main,
        episodes: &[1],
    },
    Case {
        name: "Kimetsu no Yaiba Hashira Geiko-hen",
        paths: &[
            "E:/Anime/Kimetsu no Yaiba Hashira Geiko-hen/[Judas] Kimetsu no Yaiba (Demon Slayer) (Season 05) [1080p][HEVC x265 10bit][Dual-Audio][Multi-Subs]/[Judas] Kimetsu no Yaiba - S05E01v2.mkv",
        ],
        expected: 166240,
        kind: FileKind::Main,
        episodes: &[1],
    },
];

#[test]
fn seanime_hydrator_table() {
    let container = DATA.full_container();
    let mut failures = Vec::new();
    for case in CASES {
        let mut lfs = files(case.paths);
        Matcher::new(&container).match_files(&mut lfs);
        Hydrator::new(&container, &*DATA).hydrate(&mut lfs);
        for (i, lf) in lfs.iter().enumerate() {
            let ok_id = lf.media_id == Some(AnimeId(case.expected));
            let ok_kind = lf.metadata.kind == Some(case.kind);
            let ok_ep = case
                .episodes
                .get(i)
                .is_none_or(|&e| e == lf.metadata.episode);
            if !(ok_id && ok_kind && ok_ep) {
                failures.push(format!(
                    "{}: {}\n    expected {} {:?} ep {:?}, got {:?} {:?} ep {} ({})",
                    case.name,
                    lf.name,
                    case.expected,
                    case.kind,
                    case.episodes.get(i),
                    lf.media_id,
                    lf.metadata.kind,
                    lf.metadata.episode,
                    lf.metadata.anidb_episode
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn seanime_media_tree_table() {
    for (id, abs, rel) in [
        (131586, 23, 12), // 86 Part 2
        (150672, 12, 1),  // Oshi no Ko season 2
        (21355, 51, 1),   // Re:Zero -> season 3 episode 1
    ] {
        let nodes = DATA.media_tree(AnimeId(id)).expect("tree");
        let a = MediaTreeAnalysis::new(&nodes, |i| DATA.mapping(i)).expect("analysis");
        let got = a.relative_episode(abs);
        assert_eq!(got.map(|g| g.0), Some(rel), "{id} abs {abs}: {got:?}");
    }
}

#[test]
fn now_playing_absolute_episode() {
    // No scan needed: identify runs parse + match + hydrate on the playing file.
    let container = DATA.full_container();
    let r = identify(
        Some("D:\\Downloads\\[SubsPlease] 86 - Eighty Six - 21v2 (1080p) [4B1616A5].mkv"),
        None,
        &["E:/Anime"],
        &container,
        &*DATA,
    )
    .unwrap();
    assert_eq!((r.media_id, r.episode), (AnimeId(131586), 10));
}
