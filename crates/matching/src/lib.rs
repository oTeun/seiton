// Port of Seanime (https://github.com/5rahim/seanime), Copyright (c) 5rahim, GPL-3.0.
// This crate is a derivative work and is licensed under the GNU GPL v3 or later.

//! seiton-matching: recognizing anime files and episodes (MATCH-03..14, 19).
//!
//! A Rust port of Seanime's scanner matching (`internal/library/scanner`,
//! `internal/library/anime/localfile*`, `internal/util/comparison`). Pure: no IO, no async, no
//! UI. The pipeline:
//!
//! ```text
//! path --LocalFile::new--> parsed file + folders (habari port)
//!      --Matcher (MediaContainer of collection + one-hop relations)--> media id
//!      --Hydrator (EpisodeData: AniZip mappings + prequel/sequel trees)--> episode, kind
//! ```
//!
//! [`identify`] runs the whole pipeline for the file mpv is playing.
//!
//! Deviations from Seanime (all deliberate):
//!
//! * Determinism: equal scores go to the media listed first in the [`MediaContainer`]
//!   (collection before relations); tree branches are ordered TV/ONA first, then by first air
//!   date and id. Seanime iterates Go maps, so its tie-breaks are random.
//! * Paths compare case-insensitively with either separator on every OS, and a library root
//!   must end at a path-component boundary.
//! * The user's recognition synonyms (MATCH-11) match before scoring and are also indexed as
//!   ordinary synonyms.
//! * The tree fallback (air-date layout) does not rewrite branch ranges.
//! * Seanime's config-file matching/hydration rules (MATCH-17, LATER), legacy matchers, the
//!   disabled "ignored synonyms" filter and plugin hooks are not ported.
//! * A special numbered past an *unknown* episode count keeps its number (Seanime subtracts -1).

mod comparison;
mod dice;
mod hydrator;
mod identify;
mod local_file;
mod matcher;
mod media;
mod normalize;
mod text;
mod tree;

pub use comparison::{
    IGNORED_FILENAMES, NcType, extract_nc_type, extract_season_number,
    value_contains_batch_keywords, value_contains_ignored_keywords, value_contains_nc,
    value_contains_season, value_contains_special,
};
pub use dice::dice;
pub use hydrator::{
    EpisodeData, Hydration, Hydrator, NoEpisodeData, needs_episode_data, progress_number,
};
pub use identify::{
    Identified, NotIdentified, VIDEO_EXTENSIONS, episodes_of, identify, identify_as,
    identify_known, is_video_file,
};
pub use local_file::{
    FileKind, FileMetadata, FormatHint, LocalFile, ParsedData, SeparatedPath, normalize_path,
    separate_file_path,
};
pub use matcher::{MatchOutcome, MatchReason, Matcher, MediaContainer, THRESHOLD_MATCH};
pub use media::{MatchMedia, candidate_ids, is_candidate_relation};
pub use normalize::{
    NormalizedTitle, extract_part_number, extract_year, normalize_string, normalize_title,
};
pub use text::{extract_resolution_int, is_mostly_latin, normalize_resolution, string_to_int};
pub use tree::{
    Discrepancy, EpisodeMapping, FirstEpisode, MediaTreeAnalysis, MediaTreeWalk, TreeMedia,
    find_discrepancy, walk_media_tree,
};
