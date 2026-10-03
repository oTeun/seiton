// Port of habari v0.1.12 (https://github.com/5rahim/habari), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Parser driver, keyword identification, metadata collection and clean-up (port of `parser.go`).

use crate::keyword::{KEYWORDS, KeywordCategory as KC, KeywordKind};
use crate::metadata::{Metadata, MetadataCategory as MC};
use crate::token::{TokId, TokenKind};
use crate::token_manager::Tokens;
use crate::tokenizer::tokenize;
use crate::utils::{go_lower, is_digits_only, normalize, trim_space};

pub(crate) struct Parser<'a> {
    pub filename: &'a str,
    pub toks: Tokens,
    pub metadata: Metadata,
}

/// Parses a filename (or torrent name) into [`Metadata`].
pub fn parse(filename: &str) -> Metadata {
    let mut p = Parser::new(filename);
    p.parse();
    p.clean_up();
    p.metadata
}

impl<'a> Parser<'a> {
    pub fn new(filename: &'a str) -> Self {
        let mut toks = tokenize(trim_space(filename));
        merge_decimals(&mut toks);
        Parser {
            filename,
            toks,
            metadata: Metadata::default(),
        }
    }

    pub fn parse(&mut self) {
        self.parse_file_extension();
        self.parse_keywords(true);
        self.parse_season();
        self.parse_episode();
        self.parse_episode_title();
        self.parse_title();
        self.parse_release_group();
        self.parse_keywords(false);
        self.write_formatted_title();
        self.collect_metadata();
    }

    fn parse_file_extension(&mut self) {
        let n = self.toks.len();
        if n < 2 {
            return;
        }
        let (dot, last) = (&self.toks.v[n - 2], &self.toks.v[n - 1]);
        let is_ext = dot.value == "."
            && KEYWORDS
                .find_standalone_keyword_by_value(&last.value)
                .is_some_and(|k| k.is_file_extension() || k.is_video_term());
        if is_ext {
            let id = last.id;
            self.toks.set_meta(id, MC::FileExtension);
        }
    }

    /// `normal` is habari's "normal" priority: anime types and ambiguous keywords are skipped.
    pub fn parse_keywords(&mut self, normal: bool) {
        let n = self.toks.begin_range();
        for k in 0..n {
            let id = self.toks.range_get(k);
            let t = self.toks.at(id);
            // Don't bother if the token is already a keyword
            if !(t.is_keyword() || !t.is_unknown()) {
                self.identify_keyword(id, normal);
            }
        }
        self.toks.end_range();
    }

    /// Identifies STANDALONE and multi-PART keywords for the given token.
    pub fn identify_keyword(&mut self, id: TokId, normal: bool) -> bool {
        let idx = self.toks.index_of(id);
        if idx < 0 {
            return false;
        }
        let t = &self.toks.v[idx as usize];
        match t.kind {
            TokenKind::Crc32 => {
                self.toks
                    .set_keyword(id, KC::FileChecksum, KeywordKind::Standalone);
                return true;
            }
            TokenKind::PossibleVideoRes => {
                self.toks
                    .set_keyword(id, KC::VideoResolution, KeywordKind::Standalone);
                return true;
            }
            TokenKind::Year if t.enclosed => {
                self.toks.set_keyword(id, KC::Year, KeywordKind::Standalone);
                return true;
            }
            _ => {}
        }

        let norm = normalize(&t.value);

        // Multi-token keywords (e.g. "Blu" "-" "ray")
        for kp in KEYWORDS.find_keyword_part_groups(&norm) {
            let Some(ret) = self.toks.peek_values_after(idx, kp.seq_parts) else {
                continue;
            };
            let mut merged = self.toks.v[idx as usize].value.clone();
            for r in &ret {
                merged.push_str(&self.toks.at(*r).value);
            }
            if let Some(t) = self.toks.at_mut(id) {
                t.value = merged;
                t.set_keyword(kp.category, KeywordKind::Standalone);
                t.kind = TokenKind::Word;
            }
            for r in ret {
                let i = self.toks.index_of(r);
                self.toks.remove_at(i);
            }
            return true;
        }

        // Standalone keywords (e.g. "60FPS")
        if self.toks.v[idx as usize].value.len() > 1
            && let Some(kw) = KEYWORDS.find_standalone_keyword(&norm)
        {
            // In "normal" priority, anime types are prone to false positives and ambiguous
            // keywords (e.g. "Ita" in "Bokura Ga Ita", "Final" in "... FINAL SEASON") are skipped.
            if normal && (kw.is_anime_type() || KEYWORDS.is_keyword_ambiguous(kw)) {
                return false;
            }
            self.toks.set_keyword(id, kw.category, kw.kind);
            return true;
        }

        false
    }

    /// Adds standalone anime-type keywords found in `ids` to the metadata directly
    /// (the tokens are about to be merged into a title).
    pub fn add_anime_types_of(&mut self, ids: &[TokId]) {
        for &id in ids {
            let value = &self.toks.at(id).value;
            if KEYWORDS
                .find_standalone_keyword_by_value(value)
                .is_some_and(|k| k.is_anime_type())
            {
                let v = value.clone();
                self.metadata.anime_type.push(v);
            }
        }
    }

    /// Collects the metadata elements from the parsed tokens.
    fn collect_metadata(&mut self) {
        let md = &mut self.metadata;
        md.file_name = self.filename.to_string();

        for t in &self.toks.v {
            let value = || t.value.clone();
            match t.kw_category {
                KC::Year => md.year = value(),
                KC::ReleaseVersion => md
                    .release_version
                    .push(t.normalized_value().replacen('V', "", 1)),
                KC::FileChecksum => md.file_checksum = value(),
                KC::VideoResolution => md.video_resolution = value(),
                KC::ReleaseGroup => md.release_group = value(),
                KC::AudioTerm => md.audio_term.push(value()),
                KC::AnimeType => md.anime_type.push(value()),
                KC::VideoTerm => md.video_term.push(value()),
                KC::DeviceCompat => md.device_compatibility.push(value()),
                KC::Language => md.language.push(value()),
                KC::Subtitles => md.subtitles.push(value()),
                KC::Source => md.source.push(value()),
                KC::ReleaseInformation => md.release_information.push(value()),
                _ => {}
            }

            match t.meta {
                MC::FileExtension => md.file_extension = value(),
                MC::Title => md.title = value(),
                MC::EpisodeTitle => md.episode_title = value(),
                MC::EpisodeNumber => md.episode_number.push(value()),
                MC::OtherEpisodeNumber => md.other_episode_number.push(value()),
                MC::EpisodeNumberAlt => md.episode_number_alt.push(value()),
                MC::Season => md.season_number.push(value()),
                MC::Part => md.part_number.push(value()),
                MC::VolumeNumber => md.volume_number.push(value()),
                MC::AnimeType => md.anime_type.push(value()),
                MC::AudioTerm => md.audio_term.push(value()),
                MC::DeviceCompat => md.device_compatibility.push(value()),
                MC::Language => md.language.push(value()),
                MC::Subtitles => md.subtitles.push(value()),
                MC::ReleaseGroup => md.release_group = value(),
                MC::ReleaseVersion => md.release_version.push(value()),
                MC::Source => md.source.push(value()),
                MC::VideoResolution => md.video_resolution = value(),
                MC::VideoTerm => md.video_term.push(value()),
                _ => {}
            }
        }

        if md.episode_number.is_empty() && !md.other_episode_number.is_empty() {
            md.episode_number = std::mem::take(&mut md.other_episode_number);
        }
    }

    fn write_formatted_title(&mut self) {
        let title_ids = self.toks.find_with_metadata_category(MC::Title);
        let Some(&title_id) = title_ids.first() else {
            return;
        };
        let mut title = self.toks.at(title_id).value.clone();

        // Add content between parentheses
        'paren: {
            let (Some(open), _) = self.toks.get_token_after_sd(title_id) else {
                break 'paren;
            };
            if !(self.toks.at(open).is_opening_bracket() && self.toks.at(open).value == "(") {
                break 'paren;
            }
            let Some(close) = self
                .toks
                .get_first_occurrence_after(self.toks.index_of(open), |t| t.value == ")")
            else {
                break 'paren;
            };
            if !(self.toks.at(close).is_closing_bracket() && self.toks.at(close).value == ")") {
                break 'paren;
            }
            let Some(between) = self
                .toks
                .get_from_to(self.toks.index_of(open) + 1, self.toks.index_of(close))
            else {
                break 'paren;
            };
            // Only years or unknowns are allowed between the parentheses
            let mut n = 0;
            for t in between {
                if !t.is_year() && !t.is_unknown() {
                    break 'paren;
                }
                n += 1;
            }
            if n == 0 {
                break 'paren;
            }
            title.push_str(" (");
            for (idx, t) in between[..n].iter().enumerate() {
                title.push_str(&t.value);
                if idx < n - 1 {
                    title.push(' ');
                }
            }
            title.push(')');
        }

        // Anime types, but only if they are standalone or movie types
        let anime_types = self.toks.find_with_keyword_category(KC::AnimeType);
        if anime_types.is_empty() {
            self.metadata.formatted_title = title;
            return;
        }
        let anime_types: Vec<TokId> = anime_types
            .into_iter()
            .filter(|&id| {
                // If the preceding token is a "+", don't add it to the formatted title
                if let (Some(prev), _) = self.toks.get_token_before_sd(id) {
                    let p = self.toks.at(prev);
                    if p.is_separator() && p.value == "+" {
                        return false;
                    }
                }
                let t = self.toks.at(id);
                t.is_standalone_keyword() || t.normalized_value().contains("MOVIE")
            })
            .collect();
        let other_eps = self
            .toks
            .find_with_metadata_category(MC::OtherEpisodeNumber);

        let mut includes_movie = false;
        for (idx, &id) in anime_types.iter().enumerate() {
            let t = self.toks.at(id);
            title.push(' ');
            title.push_str(&t.value);
            if let Some(&o) = other_eps.get(idx) {
                title.push(' ');
                title.push_str(&self.toks.at(o).value);
            }
            if t.normalized_value().contains("MOVIE") {
                includes_movie = true;
            }
        }

        // Include the episode title if it is a movie
        if includes_movie
            && let Some(&ep) = self
                .toks
                .find_with_metadata_category(MC::EpisodeTitle)
                .first()
        {
            title.push(' ');
            title.push_str(&self.toks.at(ep).value);
        }

        self.metadata.formatted_title = title;
    }

    fn clean_up(&mut self) {
        let md = &mut self.metadata;
        let mut versions = Vec::new();
        for list in [
            &mut md.episode_number,
            &mut md.season_number,
            &mut md.part_number,
            &mut md.volume_number,
        ] {
            if list.is_empty() {
                continue;
            }
            let vers = clean_numbers(list);
            if !vers.is_empty() {
                versions.push(vers);
            }
        }
        md.release_version.extend(versions);
    }
}

/// Merges "1" "." "5" into "1.5" (numbers followed by a dot and a number).
fn merge_decimals(toks: &mut Tokens) {
    let n = toks.begin_range();
    for k in 0..n {
        let id = toks.range_get(k);
        if toks.at(id).is_number_kind() {
            toks.check_number_with_decimal(id);
        }
    }
    toks.end_range();
}

/// Cleans every number in place; returns the release version of the last one.
fn clean_numbers(numbers: &mut [String]) -> String {
    let mut vers = String::new();
    for n in numbers {
        let (num, v) = clean_number(n);
        vers = v;
        *n = num;
    }
    vers
}

/// Splits a number into its digits and a release version:
/// `01v2` -> (`01`, `2`), `04'` -> (`04`, `2`), `03b` -> (`03`, `b`).
pub fn clean_number(number: &str) -> (String, String) {
    if is_digits_only(number) {
        return (number.to_string(), String::new());
    }
    let lower = go_lower(number);
    if let Some(idx) = lower.find('v') {
        let head = number.get(..idx).unwrap_or(number);
        let prefix = format!("{head}v");
        let pre = lower
            .strip_prefix(prefix.as_str())
            .unwrap_or_default()
            .to_string();
        return (head.to_string(), pre);
    }
    if let Some(idx) = number.find('\'') {
        return (number[..idx].to_string(), "2".to_string());
    }
    for letter in ['a', 'b', 'c'] {
        if let Some(idx) = lower.find(letter) {
            let head = number.get(..idx).unwrap_or(number);
            return (head.to_string(), letter.to_string());
        }
    }
    (number.to_string(), String::new())
}
