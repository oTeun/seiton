// Port of habari v0.1.12 (https://github.com/5rahim/habari), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Keyword tables and lookup (port of `keyword_manager.go` / `keyword_helper.go`).

use crate::utils::normalize;
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeywordCategory {
    None,
    SeasonPrefix,
    AnimeType,
    Year,
    AudioTerm,
    DeviceCompat,
    EpisodePrefix,
    PartPrefix,
    VolumePrefix,
    FileChecksum,
    FileExtension,
    Language,
    ReleaseGroup,
    ReleaseInformation,
    ReleaseVersion,
    Source,
    Subtitles,
    VideoResolution,
    VideoTerm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeywordKind {
    CombinedWithNumber,
    SeparatedWithNumber,
    OrdinalSuffix,
    Standalone,
}

#[derive(Debug)]
pub(crate) struct Keyword {
    pub value: &'static str,
    pub category: KeywordCategory,
    pub kind: KeywordKind,
}

/// A keyword split over several tokens, e.g. `BLU` + `-` + `RAY`.
#[derive(Debug)]
pub(crate) struct KeywordParts {
    pub category: KeywordCategory,
    pub prefix: &'static str,
    pub seq_parts: &'static [&'static str],
}

pub(crate) struct KeywordManager {
    pub keywords: Vec<Keyword>,
    pub keyword_parts: Vec<KeywordParts>,
    /// Keywords which are only identified in the second keyword pass.
    ambiguous: &'static [&'static str],
    /// First standalone keyword for each (upper-case) value.
    standalone: HashMap<&'static str, usize>,
}

pub(crate) static KEYWORDS: LazyLock<KeywordManager> = LazyLock::new(KeywordManager::new);

use KeywordCategory as C;
use KeywordKind as K;

impl KeywordManager {
    fn new() -> Self {
        let mut km = KeywordManager {
            keywords: Vec::with_capacity(320),
            keyword_parts: Vec::new(),
            // The parser will treat these keywords as standalone ambiguous tokens and will not
            // attempt to identify them if they are found in the first pass.
            ambiguous: &[
                "SP", "ANDROID", "ITA", "ESP", "FR", "JP", "EN", "RU", "CH", "FINAL",
            ],
            standalone: HashMap::new(),
        };

        // Season (order matters)
        km.add_group(
            C::SeasonPrefix,
            K::OrdinalSuffix,
            &["SEASON", "SAISON", "SEASONS", "SAISONS"],
        );
        km.add_group(C::SeasonPrefix, K::CombinedWithNumber, &["S"]);
        km.add_group(
            C::SeasonPrefix,
            K::SeparatedWithNumber,
            &["SEASON", "SAISON", "SEASONS", "SAISONS"],
        );

        // Episode
        km.add_group(
            C::EpisodePrefix,
            K::CombinedWithNumber,
            // NB: habari's "\x7B2C" is the two-char escape `{` followed by "2C".
            &[
                "E", "#", "{2C", "EP", "EPS", "EPISODE", "EPISODES", "CAPITULO", "EPISODIO",
                "FOLDE",
            ],
        );
        km.add_group(
            C::EpisodePrefix,
            K::SeparatedWithNumber,
            &[
                "EP", "EPS", "EPISODE", "EPISODES", "CAPITULO", "EPISODIO", "FOLDE",
            ],
        );

        // Volume
        km.add_group(
            C::VolumePrefix,
            K::CombinedWithNumber,
            &["VOL", "VOLUME", "VOLUMES"],
        );
        km.add_group(
            C::VolumePrefix,
            K::SeparatedWithNumber,
            &["VOL", "VOLUME", "VOLUMES"],
        );

        // Part
        km.add_group(
            C::PartPrefix,
            K::CombinedWithNumber,
            &["PART", "PARTS", "COUR"],
        );
        km.add_group(
            C::PartPrefix,
            K::SeparatedWithNumber,
            &["PART", "PARTS", "COUR"],
        );
        km.add_group(C::PartPrefix, K::OrdinalSuffix, &["COUR"]);

        // Anime type
        const ANIME_TYPE_NUM: &[&str] = &[
            "SP",
            "MOVIE",
            "OAD",
            "OAV",
            "ONA",
            "OVA",
            "SPECIAL",
            "SPECIALS",
            "ED",
            "ENDING",
            "NCED",
            "NCOP",
            "OPED",
            "OP",
            "OPENING",
            "番外編",
            "總集編",
            "映像特典",
            "特典",
            "特典アニメ",
        ];
        km.add_group(C::AnimeType, K::CombinedWithNumber, &["SP"]);
        km.add_group(C::AnimeType, K::CombinedWithNumber, ANIME_TYPE_NUM);
        km.add_group(C::AnimeType, K::SeparatedWithNumber, ANIME_TYPE_NUM);
        km.add_group(
            C::AnimeType,
            K::Standalone,
            &[
                "MOVIE",
                "GEKIJOUBAN",
                "ONA",
                "OVA",
                "OAV",
                "OAD",
                "SPECIALS",
                "TV",
                "ED",
                "ENDING",
                "NCED",
                "NCOP",
                "OPED",
                "OP",
                "OPENING",
                "PREVIEW",
                "PV",
                "EVENT",
                "TOKUTEN",
                "LOGO",
                "CM",
                "SPOT",
                "MENU",
            ],
        );

        km.add_parts(C::ReleaseGroup, &[("CENTRAL", &[" ", "ANIME"])]);

        // Audio term
        km.add_group(
            C::AudioTerm,
            K::Standalone,
            &[
                "2CH",
                "DTS",
                "DTS-ES",
                "DTS5.1",
                "TRUEHD5.1",
                "5.1",
                "2.0",
                "7.1",
                "AAC",
                "AACX2",
                "AACX3",
                "AACX4",
                "AC3",
                "EAC3",
                "E-AC-3",
                "FLAC",
                "FLACX2",
                "FLACX3",
                "FLACX4",
                "LOSSLESS",
                "MP3",
                "OGG",
                "VORBIS",
                "OPUS",
                "DD2",
                "DD2.0",
                "DDP",
                "DD",
                "HDMA",
                "DTSHD",
                "DUALAUDIO",
                "DUAL-AUDIO",
                "MULTIAUDIO",
                "PCM",
            ],
        );
        km.add_parts(
            C::AudioTerm,
            &[
                ("AAC", &[" ", "2", ".", "0"]),
                ("AAC2", &[".", "0"]),
                ("AAC2", &[".", "0CH"]),
                ("2", &[".", "0CH"]),
                ("5", &[".", "1"]),
                ("5", &[".", "1", "+", "2", ".", "0"]),
                ("5", &[".", "1ch"]),
                ("DTS", &["-", "ES"]),
                ("DTS", &["-", "HD"]),
                ("DTS", &["-", "HDMA"]),
                ("DTS5", &[".", "1"]),
                ("TRUEHD5", &[".", "1"]),
                ("DUAL", &["-", "AUDIO"]),
                ("DUAL", &[".", "AUDIO"]),
                ("DUAL", &[" ", "AUDIO"]),
                ("MULTI", &["-", "AUDIO"]),
                ("MULTI", &[".", "AUDIO"]),
                ("MULTI", &[" ", "AUDIO"]),
                ("DD2", &[".", "0"]),
                ("E", &["-", "AC", "-", "3"]),
                ("E", &["-", "AC3"]),
                ("EAC", &["-", "3"]),
            ],
        );

        // Video term
        km.add_group(
            C::VideoTerm,
            K::Standalone,
            &[
                "24FPS", "30FPS", "60FPS", "120FPS", "8BIT", "10BIT", "10BITS", "HI10", "HI10P",
                "HI444", "HI444P", "HI444PP", "H264", "H265", "X264", "X265", "AVC", "HEVC",
                "HEVC2", "DIVX", "DIVX5", "DIVX6", "XVID", "AV1", "VP9", "HDR", "DV", "AVI",
                "RMVB", "WMV", "WMV3", "WMV9", "HQ", "LQ", "HD", "SD", "4K",
            ],
        );
        km.add_parts(
            C::VideoTerm,
            &[
                ("23", &[".", "976FPS"]),
                ("29", &[".", "97FPS"]),
                ("8", &[".", "BIT"]),
                ("8", &["-", "BIT"]),
                ("10", &[" ", "BIT"]),
                ("10", &[".", "BIT"]),
                ("10", &["-", "BIT"]),
                ("10", &["-", "BITS"]),
                ("10", &[" ", "BITS"]),
                ("10", &[".", "BITS"]),
                ("H", &[".", "264"]),
                ("H", &[" ", "264"]),
                ("H", &[".", "265"]),
                ("H", &[" ", "265"]),
                ("X", &[".", "264"]),
                ("DOLBY", &[" ", "VISION"]),
            ],
        );

        // Release version
        km.add_group(
            C::ReleaseVersion,
            K::Standalone,
            &["V0", "V1", "V2", "V3", "V4", "V5"],
        );

        // Device compat
        km.add_group(
            C::DeviceCompat,
            K::Standalone,
            &[
                "IPAD3", "IPHONE5", "IPOD", "PS3", "XBOX", "XBOX360", "ANDROID",
            ],
        );

        // File extension (should be last)
        km.add_group(
            C::FileExtension,
            K::Standalone,
            &[
                "3GP", "AVI", "DIVX", "FLV", "M2TS", "MKV", "MOV", "MP4", "MPG", "OGM", "RM",
                "RMVB", "TS", "WEBM", "WMV",
            ],
        );

        // Language (should be enclosed)
        km.add_group(
            C::Language,
            K::Standalone,
            &[
                "ENG", "ENGLISH", "ESPANOL", "FRENCH", "JAP", "JP", "EN", "JPN", "FR", "PT-BR",
                "SPANISH", "VOSTFR", "ESP", "ITA", "SPA", "RU", "CHT", "CHS", "CH", "POR",
                "GERMAN", "GER", "DEUTSCH", "RUSSIAN", "RUS",
            ],
        );
        km.add_parts(
            C::Language,
            &[
                ("PT", &["-", "BR"]),
                ("PT", &[".", "BR"]),
                ("PT", &[" ", "BR"]),
                ("POR", &[" ", "BR"]),
                ("POR", &["-", "BR"]),
                ("SPA", &["-", "LA"]),
                ("SP", &["-", "LA"]),
            ],
        );

        // Release info
        km.add_group(
            C::ReleaseInformation,
            K::Standalone,
            &[
                "REMASTER",
                "REMASTERED",
                "UNCENSORED",
                "UNCUT",
                "TS",
                "VFR",
                "WIDESCREEN",
                "WS",
                "BATCH",
                "COMPLETE",
                "PATCH",
                "REMUX",
                "FINAL",
            ],
        );

        // Subtitles
        km.add_group(
            C::Subtitles,
            K::Standalone,
            &[
                "ASS",
                "BIG5",
                "DUB",
                "DUBBED",
                "HARDSUB",
                "HARDSUBS",
                "RAW",
                "VF",
                "SOFTSUB",
                "SOFTSUBS",
                "SUB",
                "SUBBED",
                "SUBTITLED",
                "MULTISUB",
                "MULTIAUDIO",
                "MULTISUBS",
                "MULTIAUDIOS",
            ],
        );
        km.add_parts(
            C::Subtitles,
            &[
                ("MULTIPLE", &["-", "SUBTITLE"]),
                ("MULTIPLE", &["-", "SUBTITLES"]),
                ("MULTIPLE", &[".", "SUBTITLE"]),
                ("MULTIPLE", &[".", "SUBTITLES"]),
                ("MULTIPLE", &[" ", "SUBTITLE"]),
                ("MULTIPLE", &[" ", "SUBTITLES"]),
                ("MULTI", &["_", "SUB"]),
                ("MULTI", &[" ", "SUB"]),
                ("MULTI", &["-", "SUB"]),
                ("MULTI", &[".", "SUB"]),
                ("MULTI", &["-", "SUBS"]),
                ("MULTI", &[" ", "SUBS"]),
                ("MULTI", &[".", "SUBS"]),
                ("MULTI", &["-", "AUDIO"]),
                ("MULTI", &[" ", "AUDIO"]),
                ("MULTI", &[".", "AUDIO"]),
            ],
        );

        // Source
        km.add_group(
            C::Source,
            K::Standalone,
            &[
                "BD",
                "ASF",
                "BDRIP",
                "BLURAY",
                "BLU-RAY",
                "DVD",
                "DVD5",
                "DVD9",
                "DVD-R2J",
                "DVDRIP",
                "DVD-RIP",
                "R2DVD",
                "R2J",
                "R2JDVD",
                "R2JDVDRIP",
                "HDTV",
                "HDTVRIP",
                "TVRIP",
                "TV-RIP",
                "WEBCAST",
                "WEBRIP",
                "NF",
                "NHK",
                "CR",
                "HIDIVE",
                "AMZN",
                "AT-X",
                "MX",
                "DSNP",
            ],
        );
        km.add_parts(
            C::Source,
            &[
                ("BLU", &["-", "RAY"]),
                ("BLU", &[" ", "RAY"]),
                ("DVD", &["-", "R2J"]),
                ("DVD", &["-", "RIP"]),
                ("DVD", &[" ", "RIP"]),
                ("TV", &["-", "RIP"]),
                ("TV", &[" ", "RIP"]),
                ("WEB", &[" ", "DL"]),
                ("WEB", &["-", "DL"]),
                ("WEB", &[" ", "RIP"]),
                ("WEB", &["-", "RIP"]),
            ],
        );

        // First standalone keyword wins for a given value.
        for (i, kw) in km.keywords.iter().enumerate() {
            if kw.kind == K::Standalone {
                km.standalone.entry(kw.value).or_insert(i);
            }
        }
        km
    }

    fn add_group(&mut self, category: KeywordCategory, kind: KeywordKind, group: &[&'static str]) {
        self.keywords.extend(group.iter().map(|&value| Keyword {
            value,
            category,
            kind,
        }));
    }

    fn add_parts(
        &mut self,
        category: KeywordCategory,
        group: &[(&'static str, &'static [&'static str])],
    ) {
        self.keyword_parts
            .extend(group.iter().map(|&(prefix, seq_parts)| KeywordParts {
                category,
                prefix,
                seq_parts,
            }));
    }

    /// All multi-token keyword definitions whose prefix equals `norm` (an already
    /// [`normalize`]d value).
    pub fn find_keyword_part_groups<'a>(
        &'a self,
        norm: &'a str,
    ) -> impl Iterator<Item = &'a KeywordParts> + 'a {
        self.keyword_parts
            .iter()
            .filter(move |kp| kp.prefix == norm)
    }

    /// First standalone keyword equal to `norm` (an already [`normalize`]d value).
    pub fn find_standalone_keyword(&self, norm: &str) -> Option<&Keyword> {
        self.standalone.get(norm).map(|&i| &self.keywords[i])
    }

    /// First standalone keyword equal to the (normalized) `s`.
    pub fn find_standalone_keyword_by_value(&self, s: &str) -> Option<&Keyword> {
        self.find_standalone_keyword(&normalize(s))
    }

    pub fn is_keyword_ambiguous(&self, kw: &Keyword) -> bool {
        self.ambiguous.contains(&kw.value)
    }
}

impl Keyword {
    pub fn is_combined_with_number(&self) -> bool {
        self.kind == K::CombinedWithNumber
    }
    pub fn is_separated_with_number(&self) -> bool {
        self.kind == K::SeparatedWithNumber
    }
    pub fn is_ordinal_suffix(&self) -> bool {
        self.kind == K::OrdinalSuffix
    }
    pub fn is_season_prefix(&self) -> bool {
        self.category == C::SeasonPrefix
    }
    pub fn is_anime_type(&self) -> bool {
        self.category == C::AnimeType
    }
    pub fn is_episode_prefix(&self) -> bool {
        self.category == C::EpisodePrefix
    }
    pub fn is_part_prefix(&self) -> bool {
        self.category == C::PartPrefix
    }
    pub fn is_volume_prefix(&self) -> bool {
        self.category == C::VolumePrefix
    }
    pub fn is_file_extension(&self) -> bool {
        self.category == C::FileExtension
    }
    pub fn is_video_term(&self) -> bool {
        self.category == C::VideoTerm
    }
}
