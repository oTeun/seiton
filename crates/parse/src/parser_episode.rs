// Port of habari v0.1.12 (https://github.com/5rahim/habari), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Episode number parsing (port of `parser_episode.go`).

use crate::keyword::KEYWORDS;
use crate::metadata::MetadataCategory as MC;
use crate::parser::Parser;
use crate::token::{TokId, TokenCategory as TC, TokenKind};
use crate::utils::{
    atoi, is_digits_only, is_number, is_number_or_like, is_number_zero_padded, normalize,
    slice_from_bytes,
};

impl Parser<'_> {
    pub(crate) fn parse_episode(&mut self) {
        // Check alt episode number or range, e.g. 01 (12)
        if self.parse_known_episode_alt_number() {
            return; // Stop if an episode number is found (even if the alt number is not found)
        }

        // Any unknown number token followed by "({number})", e.g. {tkn} (14)
        if self.parse_episode_by_searching_for_alt_number() {
            return;
        }

        // Combined or separated keywords other than season prefixes
        // e.g. Ep1, ED1, ED 1, OVAs 1-3, OVAs 1 ~ 3, OVA1, OVA 1v2
        // Prioritize non-enclosed keywords first
        if self.parse_keywords_with_episodes(false) {
            return;
        }

        // e.g. 01 of 24
        if self.parse_episode_by_range_separator("OF") {
            return;
        }

        // Last number before the first opening bracket, e.g. Title - 01
        if self.parse_episode_by_searching(false) {
            return;
        }

        // Enclosed keywords
        if self.parse_keywords_with_episodes(true) {
            return;
        }

        // e.g. [12]
        if self.parse_episode_by_enclosed_number() {
            return;
        }

        // e.g. Title 01
        self.parse_episode_by_searching(true);
    }

    /// e.g. 01 (12)
    fn parse_episode_by_searching_for_alt_number(&mut self) -> bool {
        for i in 0..self.toks.len() {
            let t = &self.toks.v[i];
            if !t.is_number_or_like_kind() || !t.is_unknown() {
                continue;
            }
            let id = t.id;
            // Is the token followed by "({number})"?
            let Some(([open, num, close], _)) = self.toks.category_sequence_after(
                i as isize,
                [TC::OpeningBracket, TC::Unknown, TC::ClosingBracket],
                true,
                false,
            ) else {
                continue;
            };
            if self.toks.at(open).value != "("
                || !self.toks.at(num).is_number_kind()
                || self.toks.at(close).value != ")"
            {
                continue;
            }
            self.toks.set_meta(id, MC::EpisodeNumber);
            self.toks.set_meta(num, MC::EpisodeNumberAlt);
            return true;
        }
        false
    }

    /// e.g. {epTkn} (12). Parses the alt episode number if an episode number already exists.
    /// Returns true if an episode number exists.
    fn parse_known_episode_alt_number(&mut self) -> bool {
        let eps = self.toks.find_with_metadata_category(MC::EpisodeNumber);
        let Some(&last) = eps.last() else {
            return false;
        };

        // Is the token followed by "({number})"?
        let seq = self.toks.category_sequence_after(
            self.toks.index_of(last),
            [TC::OpeningBracket, TC::Unknown, TC::ClosingBracket],
            true,
            false,
        );
        let Some(([open, num, close], _)) = seq else {
            // Check range after found episode, e.g. 01-03 (no delimiters)
            if eps.len() == 1
                && let Some([_, second]) = self.toks.check_number_range_after(last, false)
            {
                self.toks.set_meta(second, MC::EpisodeNumber);
            }
            return true;
        };

        if self.toks.at(open).value == "("
            && self.toks.at(num).is_number_kind()
            && self.toks.at(close).value == ")"
        {
            self.toks.set_meta(num, MC::EpisodeNumberAlt);
        }
        true
    }

    // ------------------------------------------------------------------------------------
    // Searching by patterns
    // ------------------------------------------------------------------------------------

    fn parse_episode_by_searching(&mut self, aggressive: bool) -> bool {
        // Case 1: check "- 01 [...]" or "- 01 480p"
        if let Some(found) = self.episode_search_case_1(aggressive) {
            return found;
        }

        // Case 2: first unknown number preceded and followed by a dash separator, e.g. "- 01 -"
        for i in 0..self.toks.len() {
            let t = &self.toks.v[i];
            if !t.is_unknown() || !t.is_number_or_like_kind() {
                continue;
            }
            let id = t.id;
            if !self.toks.found_dash_separator_before(id)
                || !self.toks.found_dash_separator_after(id)
            {
                continue;
            }
            // Not a range, e.g. "03-{numTkn} -" or "- {numTkn}-03"
            if self.toks.check_number_range_before(id, false).is_some()
                || self.toks.check_number_range_after(id, false).is_some()
            {
                continue;
            }
            self.toks.set_meta(id, MC::EpisodeNumber);
            return true;
        }

        // Case 3: last unknown number
        self.episode_search_case_3(aggressive)
    }

    /// Returns `Some(true)` when an episode was found, `None` to try the next case.
    fn episode_search_case_1(&mut self, aggressive: bool) -> Option<bool> {
        // Find the first opening bracket or metadata keyword, whatever comes first
        let bracket = self
            .toks
            .v
            .iter()
            .enumerate()
            .find(|(i, t)| (t.is_opening_bracket() || t.is_keyword()) && *i != 0)
            .map(|(_, t)| t.id)?;

        // Previous token must be an unknown number or number-like
        let (num, _) = self.toks.get_token_before_sd(bracket);
        let num = num?;
        if !self.toks.at(num).is_number_or_like_kind() || !self.toks.at(num).is_unknown() {
            return None;
        }

        // Range before, e.g. "01-{numTkn} [...]" (no delimiters)
        if let Some([_, first]) = self.toks.check_episode_range_before(num)
            && is_reasonable_episode_number(&self.toks.at(first).value)
        {
            // Make sure there is no number range before the range
            // e.g. avoid "009-1-02 [...]", where "1-02" is considered as a range
            if self.toks.check_number_range_before(first, false).is_none() {
                self.toks.set_meta(first, MC::EpisodeNumber);
                self.toks.set_meta(num, MC::EpisodeNumber);
                return Some(true);
            }
        }

        // If not searching aggressively, there must be a dash separator before the number
        if !aggressive && !self.toks.found_dash_separator_before(num) {
            return None;
        }

        // When aggressive, check that the number might really be an episode number,
        // e.g. if {numTkn} < 10, it should be zero padded to avoid false positives like "Title 2"
        if aggressive && self.toks.at(num).is_number_kind() {
            let n = atoi(&self.toks.at(num).value)?;
            if n < 10 && !is_number_zero_padded(&self.toks.at(num).value) {
                return None;
            }
            // Should be isolated; avoids "Evangelion 1.11 You Can (Not) Redo"
            if !self.toks.is_isolated(num) {
                return None;
            }
        }
        // ("Title 2v2": "2v2" can safely be identified as an episode number)

        self.toks.set_meta(num, MC::EpisodeNumber);
        Some(true)
    }

    fn episode_search_case_3(&mut self, aggressive: bool) -> bool {
        // Get the last unknown number token
        let mut last: Option<TokId> = None;
        let mut count = 0;
        for t in &self.toks.v {
            if t.is_year() {
                continue;
            }
            if t.is_number_or_like_kind() && t.is_unknown() && !t.is_keyword() {
                if t.is_number_kind() {
                    let Some(n) = atoi(&t.value) else {
                        continue;
                    };
                    if n < 10 && !is_number_zero_padded(&t.value) {
                        continue;
                    }
                }
                last = Some(t.id);
                count += 1;
            }
        }
        let Some(last) = last else {
            return false;
        };

        // Range before, e.g. "1 - {lastNumTkn} [...]"
        if let Some([_, first]) = self.toks.check_number_range_before(last, true)
            && is_reasonable_episode_number(&self.toks.at(first).value)
        {
            // Do not consider "01-1" as a range
            let skip = is_number_zero_padded(&self.toks.at(last).value)
                && !is_number_zero_padded(&self.toks.at(first).value);
            if !skip {
                self.toks.set_meta(first, MC::EpisodeNumber);
            }
            self.toks.set_meta(last, MC::EpisodeNumber);
            return true;
        }

        // If not aggressive, there must be a dash separator before the number, e.g. "- 01"
        if !aggressive && !self.toks.found_dash_separator_before(last) {
            return false;
        }

        if aggressive {
            // With more than one number, we can't be sure that it's an episode number
            if count > 1 {
                return false;
            }
            // If there is a dash separator after the number e.g. "01 -", check that it's
            // contextually relevant: not "01 - Episode title", but between some unknown tokens,
            // e.g. "Anime 01 - Episode title"
            if self.toks.found_dash_separator_after(last)
                && !self.toks.is_first_token(last)
                && !self.toks.is_between_unknown_tokens_sd(last, 2, 2)
            {
                return false;
            }

            let tok = self.toks.at(last);
            if tok.is_number_kind() {
                let Some(n) = atoi(&tok.value) else {
                    return false;
                };
                if n < 10 && !is_number_zero_padded(&tok.value) {
                    return false;
                }
                // Should be isolated
                if !self.toks.is_isolated(last) {
                    return false;
                }
                // If the season has been parsed, it should be after the season
                let (is_after, found_season) = self.toks.is_token_after_season(last);
                if found_season && !is_after {
                    return false;
                }
            } else if tok.is_number_like_kind() && !is_reasonable_episode_number(&tok.value) {
                return false;
            }
            // ("Title 2v2": "2v2" can safely be identified as an episode number)
        }

        self.toks.set_meta(last, MC::EpisodeNumber);
        true
    }

    // ------------------------------------------------------------------------------------
    // Keywords
    // ------------------------------------------------------------------------------------

    /// Parses keywords that are combined or separated with a number, other than
    /// season/volume/part prefixes (handled in `parse_season`).
    /// e.g. Ep1, ED1, ED 1, OVAs 1-3, OVAs 1 ~ 3, OVA1, OVA 1v2
    ///
    /// Returns true if an episode was found (habari also sets this for combined keywords such as
    /// "OVA1").
    fn parse_keywords_with_episodes(&mut self, process_enclosed: bool) -> bool {
        let mut found_episode = false;
        let n = self.toks.begin_range();
        for k in 0..n {
            let tkn = self.toks.range_get(k);
            let t = self.toks.at(tkn);
            if t.is_keyword() || !t.is_unknown() || t.enclosed != process_enclosed {
                continue;
            }
            let value = t.value.clone();
            let norm = normalize(&value);

            'keywords: for kw in KEYWORDS.keywords.iter().filter(|kw| {
                (kw.is_combined_with_number() || kw.is_separated_with_number())
                    && !kw.is_season_prefix()
                    && !kw.is_volume_prefix()
                    && !kw.is_part_prefix()
                    && norm.starts_with(kw.value)
            }) {
                let meta = if kw.is_episode_prefix() {
                    MC::EpisodeNumber
                } else {
                    MC::OtherEpisodeNumber
                };

                // e.g. ED1
                if kw.is_combined_with_number() {
                    let remaining = norm.strip_prefix(kw.value).unwrap_or(&norm);
                    if !remaining.is_empty() && is_number_or_like(remaining) {
                        // e.g. ED
                        let mut prefix_tkn = self.toks.new_token(kw.value);
                        prefix_tkn.set_keyword(kw.category, kw.kind);
                        prefix_tkn.kind = TokenKind::Word;

                        // e.g. 01, 1, 3
                        let mut number_tkn = self
                            .toks
                            .new_token(slice_from_bytes(&value, kw.value.len()));
                        number_tkn.set_meta(meta);
                        number_tkn.kind = if is_number(remaining) {
                            TokenKind::Number
                        } else {
                            TokenKind::NumberLike
                        };
                        let number_id = number_tkn.id;

                        // "ED1" -> "ED", "1"
                        self.toks.overwrite_and_insert_many_at(
                            self.toks.index_of(tkn),
                            vec![prefix_tkn, number_tkn],
                        );
                        found_episode = true;

                        if is_number(remaining) {
                            // e.g. ED1.5, don't bother if ED1v2
                            self.toks.check_number_with_decimal(number_id);
                        }

                        // Range, e.g. ED1-3, ED01-03, ED1 ~ 3, ED01 ~ 03
                        if let Some([_, second]) =
                            self.toks.check_number_range_after(number_id, false)
                        {
                            self.toks.set_meta(second, meta);
                        }
                        break 'keywords;
                    }
                }

                // e.g. ED 1
                if kw.is_separated_with_number()
                    && let (Some(next), _) = self.toks.get_token_after_sd(tkn)
                    && self.toks.at(next).is_number_or_like_kind()
                    && self.toks.at(next).is_unknown()
                {
                    self.toks.set_keyword(tkn, kw.category, kw.kind);
                    self.toks.set_meta(next, meta);
                    if kw.is_episode_prefix() {
                        found_episode = true;
                    }

                    // Range, e.g. ED 1-3, ED 01-03, ED 1 ~ 3, ED 01 ~ 03
                    let zero_padded = is_number_zero_padded(&self.toks.at(next).value);
                    let (next_num, found, kind) =
                        self.check_number_range_after_token(next, zero_padded);
                    if found
                        && kind == 0
                        && let Some(next_num) = next_num
                    {
                        self.toks.set_meta(next_num, meta);
                    }
                    break 'keywords;
                }
            }
        }
        self.toks.end_range();
        found_episode
    }

    // ------------------------------------------------------------------------------------
    // Enclosed episode number
    // ------------------------------------------------------------------------------------

    /// e.g. [12] or (12)
    fn parse_episode_by_enclosed_number(&mut self) -> bool {
        for i in 0..self.toks.len() {
            let t = &self.toks.v[i];
            if !t.is_unknown() || !t.is_number_or_like_kind() || !t.enclosed {
                continue;
            }
            let prev_ok = i > 0 && self.toks.v[i - 1].is_opening_bracket();
            let next_ok = self
                .toks
                .v
                .get(i + 1)
                .is_some_and(|n| n.is_closing_bracket());
            if prev_ok && next_ok {
                let id = t.id;
                self.toks.set_meta(id, MC::EpisodeNumber);
                return true;
            }
        }
        false
    }

    // ------------------------------------------------------------------------------------
    // Searching by range separator
    // ------------------------------------------------------------------------------------

    /// e.g. "01 of 24"
    fn parse_episode_by_range_separator(&mut self, value: &str) -> bool {
        for i in 0..self.toks.len() {
            let t = &self.toks.v[i];
            if !t.is_unknown() || !t.is_number_or_like_kind() {
                continue;
            }
            let num = t.id;
            let (Some(of), _) = self.toks.get_token_after_sd(num) else {
                continue;
            };
            if self.toks.at(of).normalized_value() != value {
                continue;
            }
            let (Some(second), _) = self.toks.get_token_after_sd(of) else {
                continue;
            };
            if !self.toks.at(second).is_number_or_like_kind() {
                continue;
            }
            // Found "01 of 24"
            self.toks.set_meta(num, MC::EpisodeNumber);
            // Set category to known to avoid incorrect episode title parsing
            self.toks.set_category(of, TC::Known);
            self.toks.set_meta(second, MC::OtherEpisodeNumber);
            return true;
        }
        false
    }
}

/// Whether a string can reasonably be an episode number.
/// habari's behaviour: "01", "1", "1v2" are fine; "1.1" (a decimal that parses) and the special
/// cases "3.0" / "1.11" are not.
pub(crate) fn is_reasonable_episode_number(s: &str) -> bool {
    if s == "3.0" || s == "1.11" {
        return false;
    }
    if is_digits_only(s) || is_number(s) {
        return true;
    }
    let Some(index) = s.find('.') else {
        return true;
    };
    // Atoi(decimal part) succeeding means "not reasonable"; failing leaves 0 which is <= 5.
    atoi(&s[index + 1..]).is_none()
}
