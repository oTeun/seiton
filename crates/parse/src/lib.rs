// Port of habari v0.1.12 (https://github.com/5rahim/habari), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! seiton-parse: anime filename parser (MATCH-01).
//!
//! This crate is a Rust port of [habari](https://github.com/5rahim/habari) v0.1.12
//! (GPL-3.0, Copyright (c) 5rahim), the filename parser used by Seanime. It is a faithful
//! behavioural port: tokenizer, keyword tables and every parsing stage follow the Go source, so
//! that the output for a given filename matches habari's.
//!
//! Fidelity notes:
//!
//! * Verified against habari v0.1.12 itself (built from source) on the 218 golden cases plus
//!   several hundred thousand mutated filenames: identical JSON output.
//! * habari edits its token slice while ranging over it (Go's `range` keeps the old length and
//!   backing array). That behaviour is emulated exactly (see `Tokens::begin_range`), including
//!   Go's `append` capacity growth, because it decides e.g. whether the last token of
//!   `"S1 + S2 + S3"` is still visited.
//! * `goto` is replaced by labelled loops; Go's nil-safe token methods by a `NIL` token.
//! * Go's `strings.ToUpper`/`ToLower` are per-rune simple mappings (no `ß` -> `SS`); those are
//!   used instead of Rust's full case mapping.
//!
//! * Known deviation: Go strings are byte strings. When habari slices a token at a keyword's byte
//!   length inside a multi-byte character (only reachable with U+017F `ſ`, which upper-cases to
//!   `S`), Go keeps invalid UTF-8; here the leading bytes become U+FFFD immediately. The output
//!   matches in nearly all cases, but later byte-length arithmetic on such tokens can differ.
//!
//! Performance: no regex on the hot path except two compiled-once patterns; about 13 us per
//! filename in release (218 golden cases x 20 rounds in ~57 ms on the dev machine, see
//! `tests/habari_data.rs::parse_timing`).
//!
//! ```
//! let m = seiton_parse::parse("[SubsPlease] Sousou no Frieren - 14 (1080p) [6EB72DA5].mkv");
//! assert_eq!(m.title, "Sousou no Frieren");
//! assert_eq!(m.episode_number, ["14"]);
//! assert_eq!(m.release_group, "SubsPlease");
//! ```

mod keyword;
mod metadata;
mod parser;
mod parser_episode;
mod parser_helper;
mod parser_season;
mod parser_title;
mod token;
mod token_manager;
mod tokenizer;
mod utils;

#[cfg(test)]
mod parser_tests;

pub use metadata::Metadata;
pub use parser::{clean_number, parse};
