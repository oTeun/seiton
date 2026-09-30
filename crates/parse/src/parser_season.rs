// Port of habari v0.1.12 (https://github.com/5rahim/habari), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Season / volume / part parsing (port of `parser_season.go`).

use crate::keyword::{KEYWORDS, KeywordCategory as KC, KeywordKind as KK};
use crate::metadata::{MetadataCategory as MC, metadata_category_from_keyword_prefix};
use crate::parser::Parser;
use crate::parser_helper::{extract_season_and_episode, extract_season_and_part};
use crate::token::{TokId, Token, TokenKind};
use crate::utils::{
    atoi, get_number_from_ordinal, is_number, is_number_or_like, is_number_zero_padded, normalize,
    slice_from_bytes,
};

impl Parser<'_> {
    /// Looks for season/volume/part prefixes and numbers, and episode numbers attached to them.
    /// e.g. S01E01, Season 1, S1, 1st Season, 1st Volume, 1st Part, 1st Season - 03, ...
    pub(crate) fn parse_season(&mut self) {
        // habari uses `goto tokensLoop` to restart the loop after replacing a token.
        'restart: loop {
            let n = self.toks.begin_range();
            'tokens: for k in 0..n {
                let tkn = self.toks.range_get(k);
                let t = self.toks.at(tkn);
                if !t.is_unknown() {
                    continue;
                }
                // Snapshot: the token may be replaced below while its value is still needed.
                let value = t.value.clone();
                let norm = normalize(&value);

                // Parse S01E01 by checking if the token follows the pattern
                if norm.starts_with('S') && value.len() > 3 {
                    if let Some((season, sep, episode)) = extract_season_and_episode(&value) {
                        let prefix_tkn = self.season_prefix_token();
                        let mut season_tkn = self.toks.new_token(season);
                        season_tkn.set_meta(MC::Season);
                        season_tkn.kind = TokenKind::Number;
                        let season_id = season_tkn.id;

                        let mut sep_tkn = self.toks.new_token(sep);
                        sep_tkn.set_keyword(KC::EpisodePrefix, KK::CombinedWithNumber);
                        sep_tkn.kind = if sep.len() == 1 {
                            TokenKind::Character
                        } else {
                            TokenKind::Word
                        };
                        if matches!(
                            sep_tkn.normalized_value().as_str(),
                            "SP" | "OVA" | "ONA" | "OAD"
                        ) {
                            sep_tkn.set_meta(MC::AnimeType);
                        }

                        let mut episode_tkn = self.toks.new_token(episode);
                        episode_tkn.set_meta(MC::EpisodeNumber);
                        episode_tkn.kind = if is_number(episode) {
                            // (habari checks for a decimal here, but the token is not in the list yet)
                            TokenKind::Number
                        } else {
                            TokenKind::NumberLike
                        };
                        let episode_zero_padded = is_number_zero_padded(episode);

                        self.toks.overwrite_and_insert_many_at(
                            self.toks.index_of(tkn),
                            vec![prefix_tkn, season_tkn, sep_tkn, episode_tkn],
                        );

                        // Check range, e.g. S1-3, S01-03, S1 ~ 3, S01 ~ 03
                        let (next_num, found, kind) =
                            self.check_number_range_after_token(season_id, episode_zero_padded);
                        if found
                            && kind == 0
                            && let Some(next_num) = next_num
                        {
                            // e.g. S1-3, S01-03
                            self.toks.set_meta(next_num, MC::EpisodeNumber);
                            self.toks.check_number_with_decimal(next_num);
                            continue 'tokens;
                        }
                        self.toks.end_range();
                        continue 'restart;
                    }

                    // Extract season and part
                    if let Some((season, sep, part)) = extract_season_and_part(&value) {
                        let prefix_tkn = self.season_prefix_token();
                        let mut season_tkn = self.toks.new_token(season);
                        season_tkn.set_meta(MC::Season);
                        season_tkn.kind = TokenKind::Number;

                        let mut sep_tkn = self.toks.new_token(sep);
                        sep_tkn.set_keyword(KC::PartPrefix, KK::CombinedWithNumber);
                        sep_tkn.kind = TokenKind::Character;

                        let mut part_tkn = self.toks.new_token(part);
                        part_tkn.set_meta(MC::Part);
                        part_tkn.kind = if is_number(part) {
                            TokenKind::Number
                        } else {
                            TokenKind::NumberLike
                        };

                        self.toks.overwrite_and_insert_many_at(
                            self.toks.index_of(tkn),
                            vec![prefix_tkn, season_tkn, sep_tkn, part_tkn],
                        );
                        self.toks.end_range();
                        continue 'restart;
                    }
                }

                // Combined or separated seasons/volumes/parts
                if norm.starts_with(['S', 'P', 'V']) {
                    let mut any = false;
                    'keywords: for kw in KEYWORDS.keywords.iter().filter(|kw| {
                        (kw.is_season_prefix() || kw.is_volume_prefix() || kw.is_part_prefix())
                            && norm.starts_with(kw.value)
                    }) {
                        any = true;

                        // e.g. S01
                        if kw.is_combined_with_number() {
                            let meta = metadata_category_from_keyword_prefix(kw.category);

                            // Check if token is after file metadata
                            if self.toks.is_token_after_file_metadata(tkn) {
                                break 'keywords;
                            }

                            // Is the prefix followed by a number or number-like (e.g. 01, 01v2)?
                            let remaining = norm.strip_prefix(kw.value).unwrap_or(&norm);
                            if !remaining.is_empty() && is_number_or_like(remaining) {
                                let mut prefix_tkn = self.toks.new_token(kw.value);
                                prefix_tkn.set_keyword(kw.category, kw.kind);
                                prefix_tkn.kind = TokenKind::Word;

                                let mut season_tkn = self
                                    .toks
                                    .new_token(slice_from_bytes(&value, kw.value.len()));
                                season_tkn.set_meta(meta);
                                season_tkn.kind = if is_number(remaining) {
                                    TokenKind::Number
                                } else {
                                    TokenKind::NumberLike
                                };
                                let season_id = season_tkn.id;
                                let first_zero_padded = is_number_zero_padded(remaining);

                                self.toks.overwrite_and_insert_many_at(
                                    self.toks.index_of(tkn),
                                    vec![prefix_tkn, season_tkn],
                                );

                                // e.g. "S1" "." "5" -> "S1.5" (not for S1v2)
                                if is_number(remaining) {
                                    self.toks.check_number_with_decimal(season_id);
                                }

                                // Check range, e.g. S1-3, S01-03, S1 ~ 3, S01 ~ 03
                                let (next_num, found, kind) = self
                                    .check_number_range_after_token(season_id, first_zero_padded);
                                if found && let Some(next_num) = next_num {
                                    // e.g. S1-3, S01-03
                                    if kind == 0 {
                                        self.toks.set_meta(next_num, meta);
                                        self.toks.check_number_with_decimal(next_num);
                                        break 'keywords;
                                    }
                                    // e.g. S01 - 03
                                    if kind == 1 {
                                        self.toks.set_meta(next_num, MC::EpisodeNumber);
                                        self.toks.check_number_with_decimal(next_num);
                                        break 'keywords;
                                    }
                                }
                            }
                        }

                        // e.g. Season 01
                        if kw.is_separated_with_number() {
                            let meta = metadata_category_from_keyword_prefix(kw.category);

                            // Next token (skipping delimiters) must be an unknown number or number-like
                            if let (Some(next), _) = self.toks.get_token_after_sd(tkn)
                                && self.toks.at(next).is_number_or_like_kind()
                                && self.toks.at(next).is_unknown()
                            {
                                self.toks.set_keyword(tkn, kw.category, kw.kind);
                                self.toks.set_meta(next, meta);

                                let zero_padded = is_number_zero_padded(&self.toks.at(next).value);
                                // e.g. Season 1-3, Season 01-03, Season 1 ~ 3
                                let (next_num, found, kind) =
                                    self.check_number_range_after_token(next, zero_padded);
                                if found && let Some(next_num) = next_num {
                                    if kind == 0 {
                                        self.toks.set_meta(next_num, meta);
                                        break 'keywords;
                                    }
                                    // e.g. Season 01 - 03
                                    if kind == 1 {
                                        self.toks.set_meta(next_num, MC::EpisodeNumber);
                                        break 'keywords;
                                    }
                                }
                                break 'keywords;
                            }
                        }

                        // e.g. 1st Season, first season
                        if kw.is_ordinal_suffix()
                            && let (Some(prev), _) = self.toks.get_token_before_sd(tkn)
                            && self.toks.at(prev).is_ordinal_number()
                            && self.toks.at(prev).is_unknown()
                        {
                            self.toks.set_keyword(tkn, kw.category, kw.kind);

                            if let Some(num) = get_number_from_ordinal(&self.toks.at(prev).value) {
                                self.toks.set_value(prev, num.to_string());
                                self.toks.set_meta(prev, MC::Season);
                                self.toks.set_kind(prev, TokenKind::Number);

                                // Check range ONLY for episode, e.g. 1st Season - 03
                                let (next_num, found, kind) =
                                    self.check_number_range_after_token(tkn, false);
                                if found
                                    && kind == 1
                                    && let Some(next_num) = next_num
                                {
                                    self.toks.set_meta(next_num, MC::EpisodeNumber);
                                }
                                break 'keywords;
                            }
                        }
                    }

                    if !any {
                        continue 'tokens;
                    }
                }

                // Parse 01x01
                if norm.contains('X')
                    && value.len() > 3
                    && let Some((season, sep, episode)) = extract_season_and_episode(&value)
                {
                    if season.len() > 2 {
                        continue 'tokens;
                    }

                    let mut season_tkn = self.toks.new_token(season);
                    season_tkn.set_meta(MC::Season);
                    season_tkn.kind = TokenKind::Number;

                    let mut sep_tkn = self.toks.new_token(sep);
                    sep_tkn.set_keyword(KC::EpisodePrefix, KK::CombinedWithNumber);
                    sep_tkn.kind = TokenKind::Character;

                    let mut episode_tkn = self.toks.new_token(episode);
                    episode_tkn.set_meta(MC::EpisodeNumber);
                    episode_tkn.kind = if is_number(episode) {
                        TokenKind::Number
                    } else {
                        TokenKind::NumberLike
                    };

                    self.toks.overwrite_and_insert_many_at(
                        self.toks.index_of(tkn),
                        vec![season_tkn, sep_tkn, episode_tkn],
                    );
                    self.toks.end_range();
                    continue 'restart;
                }
            }
            self.toks.end_range();
            break;
        }
    }

    /// The `S` prefix token of `S01E01`-style tokens.
    fn season_prefix_token(&mut self) -> Token {
        let mut t = self.toks.new_token("S");
        t.set_keyword(KC::SeasonPrefix, KK::CombinedWithNumber);
        t.kind = TokenKind::Character;
        t
    }

    /// Checks for a number range after `tkn`. Returns the next number token, whether a range
    /// was found, and its kind (0 = season, 1 = episode).
    pub(crate) fn check_number_range_after_token(
        &mut self,
        tkn: TokId,
        prev_number_is_padded: bool,
    ) -> (Option<TokId>, bool, i32) {
        // Range, e.g. S1-3, S01-03, S1 ~ 3, S01 ~ 03
        let Some(([sep, next], skipped)) = self.toks.category_sequence_after(
            self.toks.index_of(tkn),
            [
                crate::token::TokenCategory::Separator,
                crate::token::TokenCategory::Unknown,
            ],
            true,
            false,
        ) else {
            return (None, false, 0);
        };

        // Check episode
        if self.toks.at(next).is_number_or_like_kind() && self.toks.at(sep).is_dash_separator() {
            let value = self.toks.at(next).value.as_str();
            // e.g. S1 - 03, S01- 03
            if skipped > 0 {
                match atoi(value) {
                    Some(n) => {
                        // e.g. if < 10 -> 01, 02, 03. if > 10 -> 11, 12, 13
                        if (n < 10 && is_number_zero_padded(value)) || n >= 10 {
                            self.toks.set_meta(next, MC::EpisodeNumber);
                            return (Some(next), true, 1);
                        }
                    }
                    None => {
                        // might need to do some additional checks on the number
                        self.toks.set_meta(next, MC::EpisodeNumber);
                        return (Some(next), true, 1);
                    }
                }
            } else if !prev_number_is_padded && is_number_zero_padded(value) {
                // e.g. S1-03 (no delimiters) where 03 might be an episode; unlikely
                self.toks.set_meta(next, MC::Season);
                return (Some(next), true, 1);
            }
        }

        // Avoid this case: S1-2v2
        if !self.toks.at(next).is_number_kind() {
            return (Some(next), false, 0);
        }
        let value = self.toks.at(next).value.as_str();
        let Some(n) = atoi(value) else {
            return (Some(next), false, 0);
        };
        // Avoid this case: S01 - 3
        if n < 10 && prev_number_is_padded && !is_number_zero_padded(value) {
            return (Some(next), false, 0);
        }

        // e.g. S1-3
        self.toks.set_meta(next, MC::Season);
        (Some(next), true, 0)
    }
}
