//! Seanime `scanner/matcher_test.go` tables (TestMatcher1/2/3) against fixture data.
//!
//! Every case runs against one container holding *all* media of all cases plus their one-hop
//! relations (Seanime's test adds each case's media to a shared collection, so later cases see
//! earlier ones too; using everything at once is the stricter variant).

mod common;

use common::{DATA, files};
use seiton_core::AnimeId;
use seiton_matching::Matcher;

struct Case {
    name: &'static str,
    paths: &'static [&'static str],
    expected: u32,
}

macro_rules! cases {
    ($($name:literal => $id:literal : [$($p:literal),+ $(,)?]),+ $(,)?) => {
        &[$(Case { name: $name, expected: $id, paths: &[$($p),+] }),+]
    };
}

const CASES: &[Case] = cases![
    // TestMatcher1
    "86 Part 2 files without part info -> part 1 (the hydrator moves them)" => 116589: [
        "E:/Anime/[SubsPlease] 86 - Eighty Six (01-23) (1080p) [Batch]/[SubsPlease] 86 - Eighty Six - 20v2 (1080p) [30072859].mkv",
        "E:/Anime/[SubsPlease] 86 - Eighty Six (01-23) (1080p) [Batch]/[SubsPlease] 86 - Eighty Six - 21v2 (1080p) [4B1616A5].mkv",
        "E:/Anime/[SubsPlease] 86 - Eighty Six (01-23) (1080p) [Batch]/[SubsPlease] 86 - Eighty Six - 22v2 (1080p) [58BF43B4].mkv",
        "E:/Anime/[SubsPlease] 86 - Eighty Six (01-23) (1080p) [Batch]/[SubsPlease] 86 - Eighty Six - 23v2 (1080p) [D94B4894].mkv",
    ],
    "Diamond no Ace act II second season" => 177634: [
        "E:/Anime/Diamond no Ace/[SomeSubs] Diamond no Ace - Act II Second Season - 03 [1080p].mkv",
    ],
    // TestMatcher2
    "KonoSuba" => 21202: [
        "E:/Anime/Kono Subarashii Sekai ni Shukufuku wo!/Kono Subarashii Sekai ni Shukufuku wo! (01-10) [1080p] (Batch)/[HorribleSubs] Kono Subarashii Sekai ni Shukufuku wo! - 01 [1080p].mkv",
        "E:/Anime/Kono Subarashii Sekai ni Shukufuku wo!/Kono Subarashii Sekai ni Shukufuku wo! (01-10) [1080p] (Batch)/[HorribleSubs] Kono Subarashii Sekai ni Shukufuku wo! - 02 [1080p].mkv",
        "E:/Anime/Kono Subarashii Sekai ni Shukufuku wo!/Kono Subarashii Sekai ni Shukufuku wo! (01-10) [1080p] (Batch)/[HorribleSubs] Kono Subarashii Sekai ni Shukufuku wo! - 03 [1080p].mkv",
    ],
    "KonoSuba 2" => 21699: [
        "E:/Anime/Kono Subarashii Sekai ni Shukufuku wo! 2/KonoSuba.God's.Blessing.On.This.Wonderful.World.S02.1080p.BluRay.10-Bit.Dual-Audio.FLAC2.0.x265-YURASUKA/KonoSuba.God's.Blessing.On.This.Wonderful.World.S02E01.1080p.BluRay.10-Bit.Dual-Audio.FLAC2.0.x265-YURASUKA.mkv",
        "E:/Anime/Kono Subarashii Sekai ni Shukufuku wo! 2/KonoSuba.God's.Blessing.On.This.Wonderful.World.S02.1080p.BluRay.10-Bit.Dual-Audio.FLAC2.0.x265-YURASUKA/KonoSuba.God's.Blessing.On.This.Wonderful.World.S02E02.1080p.BluRay.10-Bit.Dual-Audio.FLAC2.0.x265-YURASUKA.mkv",
        "E:/Anime/Kono Subarashii Sekai ni Shukufuku wo! 2/KonoSuba.God's.Blessing.On.This.Wonderful.World.S02.1080p.BluRay.10-Bit.Dual-Audio.FLAC2.0.x265-YURASUKA/KonoSuba.God's.Blessing.On.This.Wonderful.World.S02E03.1080p.BluRay.10-Bit.Dual-Audio.FLAC2.0.x265-YURASUKA.mkv",
    ],
    "KnY Katanakaji no Sato-hen" => 145139: [
        "E:/Anime/Kimetsu no Yaiba Katanakaji no Sato-hen/Demon Slayer S03 1080p Dual Audio BDRip 10 bits DD x265-EMBER/S03E07-Awful Villain [703A5C5B].mkv",
    ],
    "Mushoku Tensei S1" => 108465: [
        "E:/Anime/Mushoku Tensei Isekai Ittara Honki Dasu/Mushoku Tensei S01+SP 1080p Dual Audio BDRip 10 bits DDP x265-EMBER/Mushoku Tensei S01P01 1080p Dual Audio BDRip 10 bits DD x265-EMBER/S01E01-Jobless Reincarnation V2 [911C3607].mkv",
    ],
    // TestMatcher3
    "Frieren" => 154587: ["E:/Anime/Frieren/Frieren - 01.mkv"],
    "Mob Psycho 100 III" => 140439: ["E:/Anime/Mob Psycho 100/[HorribleSubs] Mob Psycho 100 III - 01 [1080p].mkv"],
    "Jujutsu Kaisen 2nd Season" => 145064: [
        "E:/Anime/Jujutsu Kaisen Season 2/[SubsPlease] Jujutsu Kaisen 2nd Season - 01 (1080p) [12345678].mkv",
    ],
    "Dungeon Meshi" => 153518: ["E:/Anime/Dungeon Meshi/Dungeon Meshi - 01.mkv"],
    "Violet Evergarden" => 21827: [
        "E:/Anime/Violet Evergarden/[SubsPlease] Violet Evergarden - 01 (1080p) [A1B2C3D4].mkv",
        "E:/Anime/Violet Evergarden/[SubsPlease] Violet Evergarden - 02 (1080p) [E5F6G7H8].mkv",
    ],
    "Flying Witch" => 21284: ["E:/Anime/Flying Witch/[Erai-raws] Flying Witch - 01 [1080p][HEVC][Multiple Subtitle].mkv"],
    "Durarara" => 6746: [
        "E:/Anime/Durarara/Durarara.S01E01.1080p.BluRay.x264-GROUP.mkv",
        "E:/Anime/Durarara/Durarara.S01E02.1080p.BluRay.x264-GROUP.mkv",
    ],
    "HIGH CARD" => 135778: ["E:/Anime/HIGH CARD (01-12) [1080p] [Dual-Audio]/[ASW] HIGH CARD - 01 [1080p HEVC x265 10Bit][AAC].mkv"],
    "Baccano" => 2251: [
        "E:/Anime/Baccano!/[Judas] Baccano! - S01E01.mkv",
        "E:/Anime/Baccano!/[Judas] Baccano! - S01E05.mkv",
    ],
    "Kimi ni Todoke" => 6045: [
        "E:/Anime/Kimi ni Todoke/Kimi.ni.Todoke.S01.1080p.BluRay.10-Bit.Dual-Audio.FLAC.x265-YURASUKA/Kimi.ni.Todoke.S01E01.mkv",
    ],
    "Zom 100" => 159831: [
        "E:/Anime/Zom 100/Zom.100.Bucket.List.of.the.Dead.S01.1080p.BluRay.Remux.Dual.Audio.x265-EMBER/S01E01-Zom 100 [12345678].mkv",
    ],
    "Kimi ni Todoke 2nd Season" => 9656: ["E:/Anime/Kimi ni Todoke 2ND SEASON/[SubsPlease] Kimi ni Todoke 2nd Season - 01 (1080p).mkv"],
    "Durarara!!x2 Shou" => 20652: ["E:/Anime/Durarara x2 Shou/[HorribleSubs] Durarara!! x2 Shou - 01 [1080p].mkv"],
    "HIGH CARD Season 2" => 163151: ["E:/Anime/HIGH CARD Season 2/[SubsPlease] HIGH CARD Season 2 - 01 (1080p) [ABCD1234].mkv"],
    "86 Part 2" => 131586: ["E:/Anime/86 Eighty-Six Part 2/[SubsPlease] 86 Eighty-Six Part 2 - 01 (1080p).mkv"],
    "Evangelion 1.0" => 2759: ["E:/Anime/Evangelion Rebuild/Evangelion.1.0.You.Are.Not.Alone.2007.1080p.BluRay.x264-GROUP.mkv"],
    "Evangelion 2.0" => 3784: ["E:/Anime/Evangelion Rebuild/Evangelion.2.22.You.Can.Not.Advance.2009.1080p.BluRay.x265-GROUP.mkv"],
    "One Piece Film Gold" => 21335: ["E:/Anime/One Piece Movies/One.Piece.Film.Gold.2016.1080p.BluRay.x264-GROUP.mkv"],
    "Violet Evergarden S01E01" => 21827: ["E:/Anime/Violet Evergarden/Season 01/Violet Evergarden - S01E01 - Episode Title.mkv"],
    "Flying Witch (2016)" => 21284: ["E:/Anime/Flying Witch (2016)/Season 01/Flying Witch (2016) - S01E01 - Stone Seeker.mkv"],
    "Baccano! punctuation" => 2251: ["E:/Anime/Baccano!/Baccano! - 01 [BD 1080p] [5.1 Dual Audio].mkv"],
    "86 - Eighty Six dashes" => 116589: ["E:/Anime/86 - Eighty Six/86 - Eighty Six - 01 - Undertaker.mkv"],
    "Evangelion 3.0+1.0" => 3786: ["E:/Anime/Evangelion 3.0+1.0/Evangelion.3.0+1.0.Thrice.Upon.a.Time.2021.1080p.AMZN.WEB-DL.DDP5.1.x264-GROUP.mkv"],
    "Kimi wa Houkago Insomnia" => 143653: ["E:/Anime/Kimi wa Houkago Insomnia/[ASW] Kimi wa Houkago Insomnia - 01 [1080p HEVC][AAC].mkv"],
    "Insomniacs After School" => 143653: ["E:/Anime/Insomniacs After School/Insomniacs.After.School.S01E01.1080p.WEB-DL.10bit.x265-GROUP.mkv"],
    "One Piece Stampede" => 105143: ["E:/Anime/One Piece Movies/One.Piece.Stampede.2019.1080p.NF.WEB-DL.DDP5.1.H.264-GROUP.mkv"],
    "Bunny Girl Senpai" => 101291: ["E:/Anime/Bunny Girl Senpai/[SubsPlease] Bunny Girl Senpai - 01 (1080p).mkv"],
    "Seishun Buta Yarou full title" => 101291: [
        "E:/Anime/Seishun Buta Yarou/Seishun.Buta.Yarou.wa.Bunny.Girl.Senpai.no.Yume.wo.Minai.S01E01.1080p.BluRay.x264.mkv",
    ],
    "Mushoku Tensei S2" => 146065: ["E:/Anime/Mushoku Tensei S2/[SubsPlease] Mushoku Tensei S2 - 01 (1080p) [EC64C8B1].mkv"],
    "Mushoku Tensei II Part 2" => 166873: [
        "E:/Anime/Mushoku Tensei II Part 2/[Erai-raws] Mushoku Tensei II Part 2 - 06 [1080p][HEVC][Multiple Subtitle][7509990E].mkv",
    ],
    "Jobless Reincarnation S2" => 146065: ["E:/Anime/Jobless Reincarnation/Mushoku.Tensei.Jobless.Reincarnation.S02E01.1080p.CR.WEB-DL.x264.mkv"],
    "Bungou Stray Dogs S1" => 21311: ["E:/Anime/Bungou Stray Dogs/[Judas] Bungo Stray Dogs - S01E01.mkv"],
    "Bungou Stray Dogs S2" => 21679: ["E:/Anime/Bungou Stray Dogs 2nd Season/Bungou.Stray.Dogs.S02E01.1080p.BluRay.x264-GROUP.mkv"],
    "BSD 5th Season" => 163263: ["E:/Anime/BSD S5/[SubsPlease] Bungou Stray Dogs 5th Season - 01 (1080p).mkv"],
    "Golden Kamuy S3" => 110355: ["E:/Anime/Golden Kamuy 3rd Season/Golden.Kamuy.S03E01.1080p.WEB-DL.x264.mkv"],
    "Blue Lock S1" => 137822: ["E:/Anime/Blue Lock/[SubsPlease] Blue Lock - 01 (1080p).mkv"],
    "Blue Lock 2nd Season" => 163146: ["E:/Anime/Blue Lock 2nd Season/[SubsPlease] Blue Lock 2nd Season - 01 (1080p) [HASH].mkv"],
    "Violet Evergarden Gaiden (English)" => 109190: [
        "E:/Anime/Violet Evergarden Gaiden/Violet.Evergarden.Eternity.and.the.Auto.Memory.Doll.2019.1080p.BluRay.x264.mkv",
    ],
    "Zom 100 short name" => 159831: ["E:/Anime/Zom 100/[ASW] Zom 100 - 01 [1080p HEVC].mkv"],
    "Insomniacs main series, not the special" => 143653: [
        "E:/Anime/Kimi wa Houkago Insomnia/[Erai-raws] Kimi wa Houkago Insomnia - 01 [1080p].mkv",
    ],
    "Kekkai Sensen NCED" => 20727: [
        "E:/Anime/[Anime Time] Kekkai Sensen (Blood Blockade Battlefront) S01+02+OVA+Extra [Dual Audio][BD][1080p][HEVC 10bit x265][AAC][Eng Sub]/Blood Blockade Battlefront/NC/Blood Blockade Battlefront - NCED.mkv",
    ],
    "BnH 8" => 182896: [
        "E:/Anime/Boku no Hero Academia FINAL SEASON/My.Hero.Academia.S08E07.From.Aizawa.1080p.NF.WEB-DL.AAC2.0.H.264-VARYG.mkv",
    ],
    "Frieren NCED" => 154587: [
        "E:/Anime/Sousou no Frieren/Frieren Beyond Journey's End (BD Remux 1080p AVC FLAC AAC) [Dual Audio] [PMR]/Extras/NCED 02 (BD Remux 1080p AVC FLAC) [PMR].mkv",
    ],
    "NCED in Extras -> Violet Evergarden" => 21827: ["E:/Anime/Violet Evergarden/Violet Evergarden (BD 1080p)/Extras/NCED 01 (BD 1080p).mkv"],
    "NCOP in Extras -> Flying Witch" => 21284: ["E:/Anime/Flying Witch/Flying Witch BD/Extras/NCOP (BD 1080p).mkv"],
    "Ending in Extras -> Durarara" => 6746: ["E:/Anime/Durarara/Durarara BD/Extras/Ending 01.mkv"],
    "86 Part 2 folder" => 131586: ["E:/Anime/86 Eighty Six Part 2/[SubsPlease] 86 - Eighty Six - 20 (1080p).mkv"],
    "Bunny Girl short" => 101291: ["E:/Anime/Bunny Girl/Bunny.Girl.Senpai.E01.mkv"],
    "Flying Witch year" => 21284: ["E:/Anime/Flying Witch (2016)/Flying.Witch.2016.E01.1080p.BluRay.mkv"],
    "Evangelion year" => 2759: ["E:/Anime/Evangelion Rebuild/Evangelion.1.0.You.Are.Not.Alone.2007.1080p.BluRay.mkv"],
    "Violet Evergarden Gaiden" => 109190: ["E:/Anime/Violet Evergarden Gaiden/Violet.Evergarden.Gaiden.2019.1080p.BluRay.mkv"],
    "Bunny Girl movie" => 104157: [
        "E:/Anime/Seishun Buta Yarou/Seishun.Buta.Yarou.wa.Yumemiru.Shoujo.no.Yume.wo.Minai.2019.1080p.BluRay.mkv",
    ],
    "Danmachi IV Part 2" => 155211: [
        "E:/Anime/Danmachi S04P02 1080p Dual Audio BDRip 10 bits DD x265-EMBER/S04E12-Amphisbaena A Song of Despair [080E734C].mkv",
    ],
    "Gintama last movie" => 15335: [
        "E:/Anime/Gintama Movie Collection/Gintama The Movie - Capitolo Finale - Tuttofare per sempre (2013).1080p.h265.[EAC3, EAC3].[ITA, JPN].{imdb-tt2374144}.mkv",
    ],
    "Gotoubun no Hanayome＊" => 177191: ["E:/Anime/Go-toubun no Hanayome/[Shimai] Gotoubun no Hanayome＊ - 01.mkv"],
    "One Punch Man OVA" => 21416: [
        "E:/Anime/One Punch Man OVA/[Judas] One Punch Man (Seasons 1-2 + OVAs + Specials) [BD 1080p][HEVC x265 10bit][Dual-Audio][Multi-Subs]/[Judas] One-Punch Man S1/Extras/[Judas] One Punch Man - S01OVA01.mkv",
    ],
    "Revue Starlight Movie" => 113024: [
        "E:/Anime/Shoujo Kageki Revue Starlight/[neoHEVC] Revue Starlight [Season 1 + Specials + Movie] [BD 1080p x265 HEVC AAC] [Dual Audio]/Specials/Revue Starlight - S00E05 - (S1M1 - Movie).mkv",
    ],
    "ReZero 3" => 163134: [
        "E:/Anime/Re Zero kara Hajimeru Isekai Seikatsu 3rd Season (Batch + OVAs)/ReZero S03 1080p Dual Audio WEBRip DD+ x265-EMBER/S03E01-Theatrical Malice [4AB8AF98].mkv",
    ],
    "ReZero 3 (title in file)" => 163134: [
        "E:/Anime/Re Zero kara Hajimeru Isekai Seikatsu 3rd Season (Batch + OVAs)/ReZero S03 1080p Dual Audio WEBRip DD+ x265-EMBER/ReZero - S03E01-Theatrical Malice [4AB8AF98].mkv",
    ],
    "Bakemonogatari" => 5081: [
        "E:/Anime/Monogatari Series/Bakemonogatari/[Coalgirls]_Bakemonogatari_01_(1920x1080_Blu-ray_FLAC)_[E32CBBD3].mkv",
        "E:/Anime/Monogatari Series/Bakemonogatari/[Commie] Bakemonogatari - 02 [BD 1080p AAC] [1B3D8A29].mkv",
        "E:/Anime/Monogatari Series/Bakemonogatari/Bakemonogatari - 03 (BDRip 1920x1080 x264 FLAC).mkv",
        "E:/Anime/Monogatari Series/Bakemonogatari - 03 (BDRip 1920x1080 x264 FLAC).mkv",
    ],
    "Nisemonogatari" => 11597: [
        "E:/Anime/Monogatari Series/Nisemonogatari/[MTBB] Nisemonogatari - 01 (1080p BD) [5C0A0065].mkv",
        "E:/Anime/Monogatari Series/Nisemonogatari/[Commie] Nisemonogatari - 02 [DB005E82].mkv",
        "E:/Anime/Monogatari Series/Nisemonogatari/[Coalgirls]_Nisemonogatari_03_(1920x1080_Blu-ray_FLAC).mkv",
    ],
    "Nekomonogatari Kuro" => 15689: [
        "E:/Anime/Monogatari Series/Nekomonogatari (Kuro)/[Commie] Nekomonogatari (Kuro) - 01 [B085F6CB].mkv",
        "E:/Anime/Monogatari Series/Nekomonogatari (Kuro)/[Coalgirls]_Nekomonogatari_(Kuro)_02_(1920x1080_Blu-ray_FLAC)_[A38F72D0].mkv",
        "E:/Anime/Monogatari Series/Nekomonogatari (Kuro)/[MTBB] Nekomonogatari: Kuro - 03 (1080p BD) [5C0A0065].mkv",
    ],
    "Monogatari Series Second Season" => 17074: [
        "E:/Anime/Monogatari Series/Monogatari Series Second Season/[Edo] Monogatari Series: Second Season - 01 (1080p, AAC) [54F919E3].mkv",
        "E:/Anime/Monogatari Series/Monogatari Series Second Season/[Coalgirls]_Monogatari_Series_Second_Season_02_(1920x1080_Blu-ray_FLAC).mkv",
        "E:/Anime/Monogatari Series/Monogatari Series Second Season/[Commie] Monogatari Series Second Season - 03 [1080p][33BBD87B].mkv",
    ],
    "Hanamonogatari" => 20593: [
        "E:/Anime/Monogatari Series/Hanamonogatari/[Commie] Hanamonogatari - 01 [1080p][33BBD87B].mkv",
        "E:/Anime/Monogatari Series/Hanamonogatari/[MTBB] Hanamonogatari - 02 (1080p BD) [69C45B90].mkv",
        "E:/Anime/Monogatari Series/Hanamonogatari/[Coalgirls]_Hanamonogatari_03_(1920x1080_Blu-Ray_FLAC)_[C1D38A94].mkv",
    ],
    "Tsukimonogatari" => 20918: [
        "E:/Anime/Monogatari Series/Tsukimonogatari/[Commie] Tsukimonogatari - 01 [1080p][33BBD87B].mkv",
        "E:/Anime/Monogatari Series/Tsukimonogatari/[MTBB] Tsukimonogatari - 02 (1080p BD) [69C45B90].mkv",
        "E:/Anime/Monogatari Series/Tsukimonogatari/[Coalgirls]_Tsukimonogatari_03_(1920x1080_Blu-Ray_FLAC)_[C1D38A94].mkv",
    ],
    "Owarimonogatari" => 21262: [
        "E:/Anime/Monogatari Series/Owarimonogatari/[Commie] Owarimonogatari - 01 [1080p][F3E836D4].mkv",
        "E:/Anime/Monogatari Series/Owarimonogatari/[MTBB] Owarimonogatari - 02 (1080p BD).mkv",
        "E:/Anime/Monogatari Series/Owarimonogatari/[Coalgirls]_Owarimonogatari_03_(1920x1080_Blu-Ray_FLAC).mkv",
    ],
    "Koyomimonogatari" => 21520: [
        "E:/Anime/Monogatari Series/Koyomimonogatari/[Commie] Koyomimonogatari - 01 [1080p].mkv",
        "E:/Anime/Monogatari Series/Koyomimonogatari/[MTBB] Koyomimonogatari - 02 (1080p BD).mkv",
        "E:/Anime/Monogatari Series/Koyomimonogatari/[Edo] Koyomimonogatari - 03 (1080p, AAC).mkv",
    ],
    "Kizumonogatari I" => 9260: [
        "E:/Anime/Monogatari Series/Kizumonogatari/[Commie] Kizumonogatari I - Tekketsu-hen [1080p].mkv",
        "E:/Anime/Monogatari Series/Kizumonogatari/Kizumonogatari Part 1 Tekketsu [1080p].mkv",
        "E:/Anime/Monogatari Series/Kizumonogatari/[Coalgirls] Kizumonogatari I - Tekketsu-hen (1920x1080 Blu-Ray FLAC).mkv",
    ],
    "Kizumonogatari II" => 21399: [
        "E:/Anime/Monogatari Series/Kizumonogatari/[Commie] Kizumonogatari II - Nekketsu-hen [1080p].mkv",
        "E:/Anime/Monogatari Series/Kizumonogatari/[Coalgirls] Kizumonogatari II - Nekketsu-hen (1920x1080 Blu-Ray FLAC).mkv",
    ],
    "Kizumonogatari III" => 21400: [
        "E:/Anime/Monogatari Series/Kizumonogatari/[Commie] Kizumonogatari III - Reiketsu-hen [1080p].mkv",
        "E:/Anime/Monogatari Series/Kizumonogatari/[Coalgirls] Kizumonogatari III - Reiketsu-hen (1920x1080 Blu-Ray FLAC).mkv",
    ],
    "Owarimonogatari 2nd Season" => 21745: [
        "E:/Anime/Monogatari Series/Owarimonogatari 2nd Season/[Commie] Owarimonogatari Second Season - 01 [1080p].mkv",
        "E:/Anime/Monogatari Series/Owarimonogatari 2nd Season/[MTBB] Owarimonogatari 2nd Season - 02 (1080p BD).mkv",
        "E:/Anime/Monogatari Series/Owarimonogatari 2nd Season/[SomeSubs] Owarimonogatari S2 - 03 [1080p BD].mkv",
    ],
    "Zoku Owarimonogatari" => 100815: [
        "E:/Anime/Monogatari Series/Zoku Owarimonogatari/[Erai-raws] Zoku Owarimonogatari - 01 [1080p][Multiple Subtitle].mkv",
        "E:/Anime/Monogatari Series/Zoku Owarimonogatari/[MTBB] Zoku Owarimonogatari - 02 (1080p BD).mkv",
        "E:/Anime/Monogatari Series/Zoku Owarimonogatari/[Commie] Zoku Owarimonogatari - 03 [1080p].mkv",
    ],
    "Monogatari Off & Monster Season" => 173533: [
        "E:/Anime/Monogatari Series/Monogatari Series Off & Monster Season/[Erai-raws] Monogatari Series - Off & Monster Season - 01 [1080p][Multiple Subtitle][64667E46].mkv",
        "E:/Anime/Monogatari Series/Monogatari Series Off & Monster Season/[SubsPlease] Monogatari Series - Off and Monster Season - 02 (1080p) [2B23C6D3].mkv",
        "E:/Anime/Monogatari Series/Monogatari Series Off & Monster Season/[Kawaiika-Raws] Monogatari Series Off & Monster Season - 03 [WEB 1080p x265 E-AC-3][Dual-Audio].mkv",
    ],
];

#[test]
fn seanime_matcher_tables() {
    let container = DATA.full_container();
    let matcher = Matcher::new(&container);
    let mut failures = Vec::new();
    let mut total = 0;
    for case in CASES {
        for mut f in files(case.paths) {
            total += 1;
            let o = matcher.match_file(&f);
            f.media_id = o.media_id;
            if o.media_id != Some(AnimeId(case.expected)) {
                let title = |id: Option<AnimeId>| {
                    id.and_then(|i| container.get(i))
                        .map_or("-".to_owned(), |m| format!("{} ({})", m.title_safe(), m.id))
                };
                failures.push(format!(
                    "{}: {}\n    expected {}, got {} (best {}, score {:.2})",
                    case.name,
                    f.name,
                    title(Some(AnimeId(case.expected))),
                    title(o.media_id),
                    title(o.best),
                    o.score
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{}/{} files mismatched:\n{}",
        failures.len(),
        total,
        failures.join("\n")
    );
}
