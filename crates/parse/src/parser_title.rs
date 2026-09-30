// Port of habari v0.1.12 (https://github.com/5rahim/habari), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Episode title, title and release group parsing (port of `parser_title.go`).

use crate::metadata::MetadataCategory as MC;
use crate::parser::Parser;
use crate::token::{TokId, TokenCategory as TC};
use crate::tokenizer::is_matching_closing_bracket;

impl Parser<'_> {
    pub(crate) fn parse_episode_title(&mut self) {
        let episode_should_be_enclosed = self.toks.all_unknown_tokens_are_enclosed();

        // Get all tokens after the last episode number token and before an opening
        // bracket/file info metadata/EOF
        let mut ep_tkns = self.toks.find_with_metadata_category(MC::EpisodeNumber);
        if ep_tkns.is_empty() {
            ep_tkns = self
                .toks
                .find_with_metadata_category(MC::OtherEpisodeNumber);
            if ep_tkns.is_empty() {
                return;
            }
        }
        let last_ep = *ep_tkns.last().expect("non-empty");

        // Unknown tokens between the last episode number token and an opening bracket/keyword/EOF
        // e.g. "... `01` -> "episode title" -| `[` ... ]
        let tkns = self.toks.walk_and_collect_if(
            self.toks.index_of(last_ep) + 1,
            |t| {
                // If all unknown tokens are NOT enclosed, then don't collect an enclosed episode
                // title. This avoids collecting "MBS" in "Anime title - 05 (MBS 1080p)".
                if !episode_should_be_enclosed && t.enclosed {
                    return false;
                }
                // Every unknown token, not a keyword, not a separator
                t.is_unknown() && !t.is_keyword() && !t.is_separator()
            },
            |t| {
                // Stop when we encounter an opening bracket or a keyword
                (t.is_opening_bracket() && t.value == "[") || t.is_keyword()
            },
        );
        let (Some(&first), Some(&last)) = (tkns.first(), tkns.last()) else {
            return;
        };

        // e.g. "Episode title OVA": we don't remove "OVA" from the title, but add it as an
        // anime type
        self.add_anime_types_of(&tkns);

        self.toks.combine_title(first, last, MC::EpisodeTitle);
    }

    fn parse_title_if_all_enclosed(&mut self) -> bool {
        if !self.toks.all_unknown_tokens_are_enclosed() {
            return false;
        }

        // Enclosed tokens before an enclosed episode number, e.g. "[sub][anime title][01][...]"
        'by_episode: {
            let ep_tkns = self.toks.find_with_metadata_category(MC::EpisodeNumber);
            let Some(&first_ep) = ep_tkns.first() else {
                break 'by_episode;
            };

            // The first opening bracket going backwards from the episode number token
            // e.g. [ ... ] `[` <-(!) 01 ][ ... ]
            let Some(first_opening) = self
                .toks
                .get_first_occurrence_before(self.toks.index_of(first_ep), |t| {
                    t.is_opening_bracket()
                })
            else {
                break 'by_episode;
            };

            // FIX for "[sub][anime title] 01 [...]", the second opening bracket would be that of
            // the subgroup, so if the episode is enclosed, look for the second opening bracket.
            let ep_enclosed = self.toks.at(first_ep).enclosed;
            let mut second_opening = first_opening;
            if ep_enclosed {
                let Some(s) = self
                    .toks
                    .get_first_occurrence_before(self.toks.index_of(first_opening), |t| {
                        t.is_opening_bracket()
                    })
                else {
                    break 'by_episode;
                };
                second_opening = s;
            }

            // Unknown tokens between the two opening brackets
            // e.g. `[` -> "anime" -> "title" ] -| `[` 01 ][ ... ]
            let tkns = self.toks.walk_and_collect_if(
                self.toks.index_of(second_opening) + 1,
                |t| t.is_unknown() && !t.is_keyword() && !t.is_separator(),
                |t| {
                    // Stop when we encounter the first opening bracket or a keyword
                    // e.g. [Mobile_Suit_Gundam_Seed_Destiny_HD_REMASTER][07]
                    if ep_enclosed {
                        t.id == first_opening || t.is_keyword()
                    } else {
                        t.is_closing_bracket()
                    }
                },
            );
            let (Some(&first), Some(&last)) = (tkns.first(), tkns.last()) else {
                break 'by_episode;
            };
            self.toks.combine_title(first, last, MC::Title);
            return true;
        }

        // The second enclosed group, e.g. "[sub][anime title][BDRIP][...]"
        'second_group: {
            let openings = self
                .toks
                .filter(|t| t.is_opening_bracket() && t.value != "(");
            if openings.len() < 3 {
                break 'second_group;
            }

            // Unknown tokens between the second and third opening brackets
            let third = openings[2];
            let tkns = self.toks.walk_and_collect_if(
                self.toks.index_of(openings[1]) + 1,
                |t| t.is_unknown() && !t.is_keyword() && !t.is_separator(),
                |t| t.id == third || t.is_keyword(),
            );
            let (Some(&first), Some(&last)) = (tkns.first(), tkns.last()) else {
                break 'second_group;
            };
            self.toks.combine_title(first, last, MC::Title);
            return true;
        }

        false
    }

    // ------------------------------------------------------------------------------------
    // Parse title
    // ------------------------------------------------------------------------------------

    pub(crate) fn parse_title(&mut self) {
        // First try to find the title if all unknown tokens are enclosed
        if self.parse_title_if_all_enclosed() {
            return;
        }

        // e.g. "[sub] anime title ep01"
        'by_episode: {
            let ep_tkns = self.toks.find_with_metadata_category(MC::EpisodeNumber);
            let Some(&first_ep) = ep_tkns.first() else {
                break 'by_episode;
            };

            // 1st strategy: unknown tokens before the episode number token until a closing bracket
            // or SoF, e.g. "[sub `]` |- "anime title" <- `ep01`"
            let mut tkns = self.toks.walk_back_and_collect_if(
                self.toks.index_of(first_ep) - 1,
                |t| t.is_unknown() && !t.is_keyword() && !t.is_separator(),
                |t| t.is_closing_bracket() && t.value == "]",
            );
            if tkns.is_empty() {
                break 'by_episode;
            }

            // e.g. "Anime title OVA": we don't remove "OVA" from the title, but add it as an
            // anime type
            self.add_anime_types_of(&tkns);
            // Reverse the tokens because we were going backwards
            tkns.reverse();

            self.toks
                .combine_title(tkns[0], tkns[tkns.len() - 1], MC::Title);
            return;
        }

        // e.g. [sub] anime title [...]
        let non_enclosed = self
            .toks
            .filter(|t| !t.enclosed && t.is_unknown() && !t.is_keyword());
        let Some(&first_non_enclosed) = non_enclosed.first() else {
            return;
        };

        // All unknown tokens from the first non-enclosed token until an opening bracket or keyword
        // e.g. "[ignored] collected collected [ignored]"
        let mut tkns = self.toks.walk_and_collect_if(
            self.toks.index_of(first_non_enclosed),
            |t| !t.enclosed && t.is_unknown() && !t.is_keyword(),
            |t| (t.is_opening_bracket() && t.value == "[") || t.is_keyword(),
        );
        if tkns.is_empty() {
            // Fix for single-word titles not being parsed if they don't come before a known
            // keyword: no additional tokens found, continue
            tkns = non_enclosed;
        }

        // Title should not be after file info metadata like 1080p
        if self.toks.is_token_after_file_metadata(tkns[0]) {
            return;
        }

        // e.g. "Anime title OVA": we don't remove "OVA" from the title, but add it as an
        // anime type
        self.add_anime_types_of(&tkns);

        self.toks
            .combine_title(tkns[0], tkns[tkns.len() - 1], MC::Title);
    }

    // ------------------------------------------------------------------------------------
    // Release group
    // ------------------------------------------------------------------------------------

    pub(crate) fn parse_release_group(&mut self) {
        let title_tkns = self.toks.find_with_metadata_category(MC::Title);
        if !self
            .toks
            .find_with_metadata_category(MC::ReleaseGroup)
            .is_empty()
        {
            return; // Stop if release group already found
        }

        // Case where all unknown tokens before the title are enclosed
        if let Some(&title) = title_tkns.first() {
            let unknown = self.toks.walk_and_collect_if(
                0,
                |t| t.is_unknown() && !t.is_keyword() && !t.is_separator() && t.enclosed,
                |t| t.id == title,
            );
            if !unknown.is_empty() {
                self.set_or_combine_release_group(&unknown);
                return;
            }
        }

        // The first enclosed group of unknown tokens going backwards
        let mut closing = self
            .toks
            .filter(|t| t.is_closing_bracket() && t.value != ")");
        if !closing.is_empty() {
            closing.reverse();

            // Go through all closing brackets going backwards, e.g.
            //   -[ ... `]` <-(3) [              `]` <-(2) [ known `]` <-(1)
            //   -[ ... `]`       [ |- "unknown" `]` <-(!) [ known `]`
            //   Release group found: "unknown"
            for last_closing in closing {
                let closing_value = self.toks.at(last_closing).value.clone();
                // Matching opening bracket going backwards, e.g. `[` <- ... <- ... <- ]
                let Some(last_opening) =
                    self.toks
                        .get_first_occurrence_before(self.toks.index_of(last_closing), |t| {
                            t.is_opening_bracket()
                                && t.value
                                    .chars()
                                    .next()
                                    .is_some_and(|c| is_matching_closing_bracket(c, &closing_value))
                        })
                else {
                    continue;
                };

                // All non-separator tokens between the opening and closing brackets
                let unknown = self.toks.walk_and_collect_if(
                    self.toks.index_of(last_opening) + 1,
                    |t| !t.is_separator(),
                    |t| t.id == last_closing,
                );
                if unknown.is_empty() {
                    continue;
                }

                // A single character is probably not a release group
                if unknown.len() == 1 && self.toks.at(unknown[0]).value.chars().nth(1).is_none() {
                    continue;
                }
                // A keyword means it's probably not a release group
                if unknown
                    .iter()
                    .any(|&id| self.toks.at(id).is_keyword() || self.toks.at(id).is_crc32())
                {
                    continue;
                }

                self.set_or_combine_release_group(&unknown);
                return;
            }
        }

        // Last resort: an unknown word, e.g. "...-VARYG"
        let unknown = self
            .toks
            .filter(|t| t.is_unknown() && !t.is_keyword() && !t.is_separator() && t.is_word_kind());
        if unknown.is_empty() {
            return;
        }

        // Tokens inside parentheses are usually extra info, not release groups
        // e.g. "...-VARYG_(Extra_Info)" - we want VARYG, not Extra
        let all_enclosed = unknown.iter().all(|&id| self.toks.at(id).enclosed);
        let mut candidates: Vec<TokId> = unknown
            .iter()
            .copied()
            .filter(|&id| all_enclosed || !self.toks.at(id).enclosed)
            .collect();
        if candidates.is_empty() {
            candidates = unknown;
        }

        let unknown_tkn = if candidates.len() > 1 {
            candidates[candidates.len() - 1]
        } else {
            candidates[0]
        };

        if self.toks.is_token_in_first_half(unknown_tkn) {
            return;
        }

        // Take all tokens before `unknown_tkn` that are connected with a dash
        if let Some(([a, b, c], _)) = self.toks.category_sequence_before_inc(
            self.toks.index_of(unknown_tkn),
            [TC::Unknown, TC::Separator, TC::Unknown],
            false,
            false,
        ) && !self.toks.at(a).is_keyword()
            && !self.toks.at(c).is_keyword()
        {
            // Combine release group parts (a is `unknown_tkn`, going backwards)
            self.toks.combine_title(c, a, MC::ReleaseGroup);
            let _ = b;
            return;
        }
        self.toks.set_meta(unknown_tkn, MC::ReleaseGroup);
    }

    fn set_or_combine_release_group(&mut self, ids: &[TokId]) {
        if ids.len() == 1 {
            self.toks.set_meta(ids[0], MC::ReleaseGroup);
        } else {
            self.toks
                .combine_title(ids[0], ids[ids.len() - 1], MC::ReleaseGroup);
        }
    }
}
