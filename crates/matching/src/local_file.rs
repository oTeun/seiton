// Port of Seanime (https://github.com/5rahim/seanime), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Local video files: path splitting, parsed data, title variations and format hints
//! (port of `library/anime/localfile*.go`, `filesystem/mediapath.go` and parts of
//! `scanner/title_normalization.go`).

use crate::comparison::{
    is_ignored_filename, value_contains_ignored_keywords, value_contains_nc, value_contains_special,
};
use crate::text::{go_lower, go_regex, int_to_roman, integer_to_ordinal, string_to_int};
use regex::Regex;
use seiton_core::AnimeId;
use std::sync::LazyLock;

static FILE_OVA: LazyLock<Regex> =
    LazyLock::new(|| go_regex(r"(?i)(?:\b|_|\d)(?:OVA|OAD|OAV)\s*\d*(?:\b|_)"));
static FILE_SPECIAL: LazyLock<Regex> =
    LazyLock::new(|| go_regex(r"(?i)(?:\b|_)(?:SP|Specials?)\s*\d*(?:\b|_)"));
static FILE_MOVIE: LazyLock<Regex> =
    LazyLock::new(|| go_regex(r"(?i)(?:\b|_)(?:Movie|Film|Gekijouban|Gekijō|Gekijyou)(?:\b|_)"));
static EXTRAS_FOLDER: LazyLock<Regex> =
    LazyLock::new(|| go_regex(r"(?i)(?:^|[/\\])(Extras?|Specials?)(?:[/\\]|$)"));

/// Kind of episode a file holds once hydrated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileKind {
    /// Trackable main episode.
    Main,
    /// OVA, ONA, special episode...
    Special,
    /// Opening, ending, trailer... ("non-content").
    Nc,
}

impl FileKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FileKind::Main => "main",
            FileKind::Special => "special",
            FileKind::Nc => "nc",
        }
    }
}

/// Parsed name of a file or folder (Seanime `LocalFileParsedData`). Single values go to the
/// scalar field, ranges (more than one number) to the `*_range` field.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedData {
    pub original: String,
    /// habari's *formatted* title (may include "(2012)" or "Movie 11").
    pub title: String,
    pub release_group: String,
    pub season: String,
    pub season_range: Vec<String>,
    pub part: String,
    pub part_range: Vec<String>,
    pub episode: String,
    pub episode_range: Vec<String>,
    pub episode_title: String,
    pub year: String,
}

impl ParsedData {
    /// Parse a file or folder name with the habari port.
    pub fn parse(original: &str) -> Self {
        let md = seiton_parse::parse(original);
        let (season, season_range) = single_or_range(md.season_number);
        let (episode, episode_range) = single_or_range(md.episode_number);
        let (part, part_range) = single_or_range(md.part_number);
        ParsedData {
            original: original.to_owned(),
            title: md.formatted_title,
            release_group: md.release_group,
            season,
            season_range,
            part,
            part_range,
            episode,
            episode_range,
            episode_title: md.episode_title,
            year: md.year,
        }
    }
}

fn single_or_range(mut v: Vec<String>) -> (String, Vec<String>) {
    if v.len() == 1 {
        (v.pop().unwrap_or_default(), Vec::new())
    } else {
        (String::new(), v)
    }
}

/// Episode assignment produced by the hydrator.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileMetadata {
    /// Episode number relative to the matched media (0 = episode zero / unknown).
    pub episode: i32,
    /// First episode of a file with a double one (`episode` is the last); else `episode`.
    pub first_episode: i32,
    /// AniDB-style key: "1", "S1", "OP1"...
    pub anidb_episode: String,
    /// `None` until hydrated.
    pub kind: Option<FileKind>,
}

/// A video file under a library folder (Seanime `LocalFile`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocalFile {
    pub path: String,
    /// File name (last path component).
    pub name: String,
    pub parsed: ParsedData,
    /// Folders between the library root and the file, root first.
    pub parsed_folders: Vec<ParsedData>,
    pub metadata: FileMetadata,
    /// Match pinned by the user (MATCH-16).
    pub locked: bool,
    pub ignored: bool,
    pub media_id: Option<AnimeId>,
}

/// Path split into file name and the folder names below the matched library root.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SeparatedPath {
    pub filename: String,
    pub dirnames: Vec<String>,
    /// The library root that matched, if any.
    pub root: Option<String>,
}

fn is_sep(c: char) -> bool {
    c == '/' || c == '\\'
}

/// Seanime `NormalizePath`, platform-independent: `\` -> `/` and lowercase.
///
/// Seanime lowercases on Windows only. Seiton always compares case-insensitively so that the
/// same library behaves identically on every OS (and the ported tests, written on Windows with
/// `E:/ANIME` roots for `E:/Anime/...` files, pass everywhere).
pub fn normalize_path(path: &str) -> String {
    go_lower(&path.replace('\\', "/"))
}

/// Seanime `SeparateFilePathS`: strip the longest matching library root, then split.
///
/// Deviations: the root must end at a path-component boundary (Seanime would treat
/// `E:/Anime2/x.mkv` as inside `E:/Anime`), and both separators are accepted on every OS.
pub fn separate_file_path<S: AsRef<str>>(path: &str, roots: &[S]) -> SeparatedPath {
    let mut roots: Vec<&str> = roots.iter().map(AsRef::as_ref).collect();
    roots.sort_by_key(|r| std::cmp::Reverse(r.len()));
    let norm = normalize_path(path);
    let mut rest = path;
    let mut matched = None;
    for r in roots {
        let nr = normalize_path(r);
        let nr = nr.trim_end_matches('/');
        if nr.is_empty() || !norm.starts_with(nr) {
            continue;
        }
        let at_boundary = norm[nr.len()..].is_empty() || norm[nr.len()..].starts_with('/');
        if !at_boundary {
            continue;
        }
        let root_len = r.trim_end_matches(is_sep).len();
        if let Some(stripped) = path.get(root_len..) {
            rest = stripped;
            matched = Some(r.to_owned());
            break;
        }
    }
    let mut parts: Vec<&str> = rest.split(is_sep).filter(|p| !p.is_empty()).collect();
    let filename = parts.pop().unwrap_or_default().to_owned();
    SeparatedPath {
        filename,
        dirnames: parts.into_iter().map(str::to_owned).collect(),
        root: matched,
    }
}

impl LocalFile {
    /// Parse a file path (Seanime `NewLocalFileS`). `roots` are the library folders; only the
    /// folders below the matching root are parsed as folder titles.
    pub fn new<S: AsRef<str>>(path: &str, roots: &[S]) -> Self {
        let sp = separate_file_path(path, roots);
        Self::from_parts(path, &sp.filename, &sp.dirnames)
    }

    /// Build from an already split path.
    pub fn from_parts<S: AsRef<str>>(path: &str, filename: &str, dirnames: &[S]) -> Self {
        LocalFile {
            path: path.to_owned(),
            name: filename.to_owned(),
            parsed: ParsedData::parse(filename),
            parsed_folders: dirnames
                .iter()
                .map(AsRef::as_ref)
                .filter(|d| !d.is_empty())
                .map(ParsedData::parse)
                .collect(),
            ..Default::default()
        }
    }

    pub fn normalized_path(&self) -> String {
        normalize_path(&self.path)
    }

    /// Same file (case-insensitive, separator-insensitive path comparison).
    pub fn same_path(&self, path: &str) -> bool {
        self.normalized_path() == normalize_path(path)
    }

    /// Seanime `IsInDir` (prefix check on normalized paths, at a component boundary).
    pub fn is_in_dir(&self, dir: &str) -> bool {
        let p = self.normalized_path();
        let d = normalize_path(dir);
        let d = d.trim_end_matches('/');
        !d.is_empty() && p.starts_with(d) && p[d.len()..].starts_with('/')
    }

    /// Seanime `IsAtRootOf`: the file's parent directory is `dir`.
    pub fn is_at_root_of(&self, dir: &str) -> bool {
        let p = self.normalized_path();
        let parent = p.rsplit_once('/').map_or("", |(a, _)| a);
        parent == normalize_path(dir).trim_end_matches('/')
    }

    pub fn is_main(&self) -> bool {
        self.metadata.kind == Some(FileKind::Main)
    }

    /// Parsed episode as a number (decimals truncated), if any.
    ///
    /// A file carrying a range ("Show - 01-02.mkv", a double episode) stands for the highest
    /// number of the range (MATCH-10): watching it completes progress up to that episode. The
    /// highest, not the last, so a reversed range ("02-01") agrees with Now Playing (DET-05).
    /// The range itself stays in `parsed.episode_range` for the progress update.
    pub fn parsed_episode(&self) -> Option<i32> {
        if !self.parsed.episode.is_empty() {
            string_to_int(&self.parsed.episode)
        } else {
            self.parsed
                .episode_range
                .iter()
                .filter_map(|e| string_to_int(e))
                .max()
        }
    }

    /// How many episodes come after the first one of a file carrying a range (0 = one episode).
    pub fn range_len(&self) -> i32 {
        if !self.parsed.episode.is_empty() {
            return 0;
        }
        let numbers = || {
            self.parsed
                .episode_range
                .iter()
                .filter_map(|e| string_to_int(e))
        };
        numbers()
            .max()
            .zip(numbers().min())
            .map_or(0, |(last, first)| last - first)
    }

    fn valid_folders(&self) -> impl Iterator<Item = &ParsedData> {
        self.parsed_folders.iter().filter(|f| {
            let clean = go_lower(f.title.trim());
            !clean.is_empty()
                && !is_ignored_filename(&clean)
                && !value_contains_ignored_keywords(&f.original)
        })
    }

    /// Title of the closest folder that is not a keyword folder ("Specials", "Extras"...).
    pub fn folder_title(&self) -> &str {
        self.valid_folders().last().map_or("", |f| f.title.as_str())
    }

    /// Every valid folder title, root first.
    pub fn all_folder_titles(&self) -> Vec<&str> {
        self.valid_folders().map(|f| f.title.as_str()).collect()
    }

    /// File title, else the closest folder title.
    pub fn parsed_title(&self) -> &str {
        if self.parsed.title.is_empty() {
            self.folder_title()
        } else {
            &self.parsed.title
        }
    }

    /// MATCH-04, Seanime `GetTitleVariations`: the strings the matcher scores against media titles.
    pub fn title_variations(&self) -> Vec<String> {
        let first_folder_int = |f: fn(&ParsedData) -> &str| {
            self.parsed_folders
                .iter()
                .find(|p| !f(p).is_empty())
                .and_then(|p| string_to_int(f(p)))
                .unwrap_or(0)
        };
        let folder_season = first_folder_int(|p| &p.season);
        let season = if self.parsed.season.is_empty() {
            0
        } else {
            string_to_int(&self.parsed.season).unwrap_or(0)
        };
        let part = first_folder_int(|p| &p.part);

        let file_title = self.parsed.title.as_str();
        let folder_title = self.folder_title();
        let all_folder_titles = self.all_folder_titles();
        if file_title.is_empty() && folder_title.is_empty() && all_folder_titles.is_empty() {
            return Vec::new();
        }

        let both = !file_title.is_empty() && !folder_title.is_empty();
        let both_similar = both && folder_title.contains(file_title);

        let mut primary: Vec<&str> = Vec::with_capacity(2);
        if !file_title.is_empty() {
            primary.push(file_title);
        }
        if !folder_title.is_empty() && folder_title != file_title {
            primary.push(folder_title);
        }
        let extra: Vec<&str> = all_folder_titles
            .iter()
            .copied()
            .filter(|t| !primary.contains(t))
            .collect();

        let mut v: Vec<String> = primary
            .iter()
            .chain(&extra)
            .map(|t| t.to_string())
            .collect();

        if part > 0 {
            for t in &primary {
                v.push(format!("{t} Part {part}"));
                v.push(format!("{t} Part {}", integer_to_ordinal(part)));
                v.push(format!("{t} Cour {part}"));
                let roman = int_to_roman(part);
                if !roman.is_empty() {
                    v.push(format!("{t} Part {roman}"));
                }
            }
        }

        if folder_season > 0 || season > 0 {
            let seas = if season > 0 { season } else { folder_season };
            for t in &primary {
                v.push(format!("{t} Season {seas}"));
                v.push(format!("{t} S{seas}"));
                v.push(format!("{t} S{seas:02}"));
                v.push(format!("{t} {} Season", integer_to_ordinal(seas)));
                v.push(format!("{t} {seas}"));
            }
            if part > 0 {
                for t in &primary {
                    v.push(format!("{t} Season {seas} Part {part}"));
                    v.push(format!("{t} S{seas} Part {part}"));
                }
            }
        }

        if both && !both_similar {
            v.push(format!("{folder_title} {file_title}"));
        }

        let mut seen = std::collections::HashSet::new();
        v.retain(|t| seen.insert(t.clone()));

        if v.is_empty() {
            if !folder_title.is_empty() {
                v.push(folder_title.to_owned());
            }
            if !file_title.is_empty() {
                v.push(file_title.to_owned());
            }
        }
        v
    }

    /// Original file name with the episode title and release group masked, so their words do
    /// not trigger the NC/special patterns.
    fn regex_comp_filename(&self) -> String {
        let mut s = self.parsed.original.clone();
        if !self.parsed.episode_title.is_empty() {
            s = s.replacen(&self.parsed.episode_title, "PLACEHOLDER", 1);
        }
        if !self.parsed.release_group.is_empty() {
            s = s.replacen(&self.parsed.release_group, "PLACEHOLDER", 1);
        }
        s
    }

    /// Opening/ending/trailer... (Seanime `IsProbablyNC`).
    pub fn is_probably_nc(&self) -> bool {
        value_contains_nc(&self.regex_comp_filename())
    }

    /// OVA/ONA/SP/S00Exx... (Seanime `IsProbablySpecial`).
    pub fn is_probably_special(&self) -> bool {
        value_contains_special(&self.regex_comp_filename())
    }

    /// MATCH-09: format hinted by the file name, or an Extras/Specials folder (Seanime
    /// `getFileFormatType`). Folder names are not used otherwise: batch folders such as
    /// "Seasons 1-2 + OVAs" would mislead.
    pub fn format_hint(&self) -> FormatHint {
        let name = &self.name;
        if value_contains_nc(name) {
            FormatHint::Nc
        } else if FILE_OVA.is_match(name) {
            FormatHint::Ova
        } else if FILE_SPECIAL.is_match(name) {
            FormatHint::Special
        } else if FILE_MOVIE.is_match(name) {
            FormatHint::Movie
        } else if EXTRAS_FOLDER.is_match(&self.path) {
            FormatHint::Special
        } else {
            FormatHint::Unknown
        }
    }

    /// Season signal: parsed season, else a folder's, else extracted from the file title, else
    /// from a folder title (-1 if none).
    pub(crate) fn season_signal(&self) -> i32 {
        self.signal(|p| &p.season, crate::comparison::extract_season_number)
    }

    /// Part signal, same order as [`season_signal`](Self::season_signal).
    pub(crate) fn part_signal(&self) -> i32 {
        self.signal(|p| &p.part, crate::normalize::extract_part_number)
    }

    fn signal(&self, field: fn(&ParsedData) -> &String, extract: fn(&str) -> i32) -> i32 {
        if !field(&self.parsed).is_empty()
            && let Some(v) = string_to_int(field(&self.parsed))
        {
            return v;
        }
        for f in &self.parsed_folders {
            if !field(f).is_empty()
                && let Some(v) = string_to_int(field(f))
            {
                return v;
            }
        }
        if !self.parsed.title.is_empty() {
            let v = extract(&self.parsed.title);
            if v > 0 {
                return v;
            }
        }
        for f in &self.parsed_folders {
            if !f.title.is_empty() {
                let v = extract(&f.title);
                if v > 0 {
                    return v;
                }
            }
        }
        -1
    }

    /// Year signal: the file's parsed year only.
    pub(crate) fn year_signal(&self) -> i32 {
        if self.parsed.year.is_empty() {
            -1
        } else {
            string_to_int(&self.parsed.year).unwrap_or(-1)
        }
    }
}

/// Content format suggested by a file name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatHint {
    Unknown,
    Ova,
    Special,
    Movie,
    Nc,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lf(path: &str, root: &str) -> LocalFile {
        LocalFile::new(path, &[root])
    }

    // localfile_test.go TestNewLocalFile
    #[test]
    fn new_local_file() {
        for (path, root, name, folders) in [
            (
                "E:\\Anime\\Bungou Stray Dogs 5th Season\\[SubsPlease] Bungou Stray Dogs - 61 (1080p) [F609B947].mkv",
                "E:\\Anime",
                "[SubsPlease] Bungou Stray Dogs - 61 (1080p) [F609B947].mkv",
                1,
            ),
            (
                "E:\\Anime\\Bungou Stray Dogs 5th Season\\[SubsPlease] Bungou Stray Dogs - 61 (1080p) [F609B947].mkv",
                "E:/ANIME",
                "[SubsPlease] Bungou Stray Dogs - 61 (1080p) [F609B947].mkv",
                1,
            ),
            (
                "/mnt/Anime/Bungou Stray Dogs/Bungou Stray Dogs 5th Season/[SubsPlease] Bungou Stray Dogs - 61 (1080p) [F609B947].mkv",
                "/mnt/Anime",
                "[SubsPlease] Bungou Stray Dogs - 61 (1080p) [F609B947].mkv",
                2,
            ),
        ] {
            let f = lf(path, root);
            assert_eq!(f.name, name);
            assert_eq!(f.parsed_folders.len(), folders, "{path}");
        }
    }

    // #244: a double-episode file parses to a range and stands for its highest episode.
    #[test]
    fn range_episode_uses_highest_number() {
        let f = lf("E:/Anime/Show/[G] Show - 01-02 [1080p].mkv", "E:/Anime");
        assert_eq!(f.parsed.episode, "");
        assert_eq!(f.parsed.episode_range, ["01", "02"]);
        assert_eq!(f.parsed_episode(), Some(2));

        let f = lf("E:/Anime/Show/[G] Show - 05 [1080p].mkv", "E:/Anime");
        assert_eq!(f.parsed_episode(), Some(5));

        // A reversed range still stands for its highest number.
        let mut f = lf("E:/Anime/Show/[G] Show - 01-02 [1080p].mkv", "E:/Anime");
        f.parsed.episode_range = vec!["02".into(), "01".into()];
        assert_eq!(f.parsed_episode(), Some(2));
    }

    #[test]
    fn root_must_end_at_boundary() {
        let sp = separate_file_path("E:/Anime2/Show/x.mkv", &["E:/Anime"]);
        assert_eq!(sp.root, None);
        let sp = separate_file_path("E:/Anime/Show/x.mkv", &["E:/Anime/", "E:/"]);
        assert_eq!(sp.root.as_deref(), Some("E:/Anime/"));
        assert_eq!(sp.dirnames, ["Show"]);
    }

    // localfile_helper_test.go (Windows-only expectations hold everywhere here)
    #[test]
    fn paths() {
        let bsd = "E:/Anime/Bungou Stray Dogs 5th Season/Bungou Stray Dogs/[SubsPlease] Bungou Stray Dogs - 61 (1080p) [F609B947].mkv";
        let shana = "E:/Anime/Shakugan No Shana/Shakugan No Shana I/Opening/OP01.mkv";
        assert_eq!(
            lf(bsd, "E:/ANIME").normalized_path(),
            "e:/anime/bungou stray dogs 5th season/bungou stray dogs/[subsplease] bungou stray dogs - 61 (1080p) [f609b947].mkv"
        );
        assert!(lf(bsd, "E:/ANIME").is_in_dir("E:/ANIME/Bungou Stray Dogs 5th Season"));
        assert!(lf(shana, "E:/ANIME").is_in_dir("E:/ANIME/Shakugan No Shana"));
        assert!(!lf(shana, "E:/ANIME").is_in_dir("E:/ANIME/Shakugan No Shana I"));
        assert!(!lf(bsd, "E:/ANIME").is_at_root_of("E:/ANIME/Bungou Stray Dogs 5th Season"));
        assert!(!lf(shana, "E:/ANIME").is_at_root_of("E:/ANIME/Shakugan No Shana"));
        assert!(
            lf(shana, "E:/ANIME")
                .is_at_root_of("E:/ANIME/Shakugan No Shana/Shakugan No Shana I/Opening")
        );
        let other = bsd.replace("E:/Anime", "E:/ANIME");
        assert!(lf(bsd, "E:/Anime").same_path(&other));
        assert!(!lf(bsd, "E:/ANIME").same_path(&bsd.replace("- 61", "- 62")));
    }

    fn sorted(mut v: Vec<String>) -> Vec<String> {
        v.sort();
        v
    }

    #[test]
    fn title_variations() {
        let cases: &[(&str, &[&str])] = &[
            (
                "E:/Anime/Bungou Stray Dogs 5th Season/Bungou Stray Dogs/[SubsPlease] Bungou Stray Dogs - 61 (1080p) [F609B947].mkv",
                &[
                    "Bungou Stray Dogs",
                    "Bungou Stray Dogs 5th Season",
                    "Bungou Stray Dogs Season 5",
                    "Bungou Stray Dogs S5",
                    "Bungou Stray Dogs S05",
                    "Bungou Stray Dogs 5",
                ],
            ),
            (
                "E:/Anime/Shakugan No Shana/Shakugan No Shana I/Opening/OP01.mkv",
                &["Shakugan No Shana I", "Shakugan No Shana"],
            ),
            (
                "E:/ANIME/Omoi, Omoware, Furi, Furare/[GJM] Love Me, Love Me Not (BD 1080p) [841C23CD].mkv",
                &[
                    "Love Me, Love Me Not",
                    "Omoi, Omoware, Furi, Furare",
                    "Omoi, Omoware, Furi, Furare Love Me, Love Me Not",
                ],
            ),
            (
                "E:/ANIME/Violet Evergarden Gaiden Eien to Jidou Shuki Ningyou/Violet.Evergarden.Gaiden.2019.1080..Dual.Audio.BDRip.10.bits.DD.x265-EMBER.mkv",
                &[
                    "Violet Evergarden Gaiden Eien to Jidou Shuki Ningyou",
                    "Violet Evergarden Gaiden 2019",
                    "Violet Evergarden Gaiden Eien to Jidou Shuki Ningyou Violet Evergarden Gaiden 2019",
                ],
            ),
            (
                "E:/ANIME/Violet Evergarden S01+Movies+OVA 1080p Dual Audio BDRip 10 bits DD x265-EMBER/01. Season 1 + OVA/S01E01-'I Love You' and Auto Memory Dolls [F03E1F7A].mkv",
                &[
                    "Violet Evergarden",
                    "Violet Evergarden S1",
                    "Violet Evergarden Season 1",
                    "Violet Evergarden 1st Season",
                    "Violet Evergarden S01",
                    "Violet Evergarden 1",
                ],
            ),
        ];
        for (path, want) in cases {
            let got = lf(path, "E:/ANIME").title_variations();
            let want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
            assert_eq!(sorted(got), sorted(want), "{path}");
        }

        let got = lf(
            "E:/ANIME/Boku no Hero Academia FINAL SEASON/My.Hero.Academia.S08E07.From.Aizawa.1080p.NF.WEB-DL.AAC2.0.H.264-VARYG.mkv",
            "E:/ANIME",
        )
        .title_variations();
        for s in [
            "Boku no Hero Academia FINAL SEASON",
            "My Hero Academia Season 8",
        ] {
            assert!(got.iter().any(|g| g == s), "{s} not in {got:?}");
        }
    }

    #[test]
    fn parsed_and_folder_titles() {
        let f = lf(
            "E:/Anime/Bungou Stray Dogs 5th Season/Bungou Stray Dogs/[SubsPlease] Bungou Stray Dogs - 61 (1080p) [F609B947].mkv",
            "E:/ANIME",
        );
        assert_eq!(f.parsed_title(), "Bungou Stray Dogs");
        let f = lf(
            "E:/Anime/Shakugan No Shana/Shakugan No Shana I/Opening/OP01.mkv",
            "E:/ANIME",
        );
        assert_eq!(f.parsed_title(), "Shakugan No Shana I");
        assert_eq!(f.folder_title(), "Shakugan No Shana I");
        let f = lf(
            "E:/Anime/Bungou Stray Dogs 5th Season/S05E11 - Episode Title.mkv",
            "E:/ANIME",
        );
        assert_eq!(f.folder_title(), "Bungou Stray Dogs");
    }

    // matcher_test.go TestGetFileFormatType
    #[test]
    fn format_hints() {
        use FormatHint::*;
        let cases = [
            (
                "E:/Anime/One Punch Man/[Judas] One Punch Man - S01OVA01.mkv",
                Ova,
            ),
            ("E:/Anime/Title/Title OVA 01.mkv", Ova),
            ("E:/Anime/Title/Title OAD 01.mkv", Ova),
            ("E:/Anime/Title/[Sub] Title SP01.mkv", Special),
            ("E:/Anime/Title/Title Movie 1080p.mkv", Movie),
            ("E:/Anime/Title/Title - NCED.mkv", Nc),
            ("E:/Anime/Title/Title - NCOP 01.mkv", Nc),
            ("E:/Anime/One Punch Man/One Punch Man - 01.mkv", Unknown),
            (
                "E:/Anime/One Punch Man/One.Punch.Man.S01E01.1080p.mkv",
                Unknown,
            ),
            ("E:/Anime/One Punch Man OVA/One Punch Man - 01.mkv", Unknown),
            (
                "E:/Anime/[Judas] One Punch Man (Seasons 1-2 + OVAs + Specials) [BD 1080p]/[Judas] One-Punch Man S1/One Punch Man - 01.mkv",
                Unknown,
            ),
            (
                "E:/Anime/One Punch Man Series (+OVA)/One Punch Man/One Punch Man - 01.mkv",
                Unknown,
            ),
            (
                "E:/Anime/Title Complete (TV + OVA + Specials)/Season 1/Title - 01.mkv",
                Unknown,
            ),
            (
                "E:/Anime/One Punch Man Series (+OVA)/Extras/[Judas] One Punch Man - S01OVA01.mkv",
                Ova,
            ),
            ("E:/Anime/One Punch Man OVA/One Punch Man OVA - 01.mkv", Ova),
            ("E:/Anime/Title Specials/Title - SP01.mkv", Special),
            ("E:/Anime/Title/Extras/NCED 01.mkv", Nc),
            ("E:/Anime/Title/Extras/Extra Episode 01.mkv", Special),
        ];
        for (path, want) in cases {
            assert_eq!(lf(path, "E:/Anime").format_hint(), want, "{path}");
        }
    }
}
