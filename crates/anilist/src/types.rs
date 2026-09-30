//! Public result types.

use crate::convert::ListItem;
use seiton_core::{Anime, AnimeId, ScoreFormat};
use serde::{Deserialize, Serialize};

/// The authenticated user (`Viewer`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Viewer {
    pub id: u64,
    pub name: String,
    pub avatar_url: Option<String>,
    pub score_format: ScoreFormat,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalLink {
    pub site: String,
    pub url: String,
    /// AniList `ExternalLinkType` ("STREAMING", "INFO", "SOCIAL"), empty when unknown.
    pub kind: String,
}

/// Complete media details for the dialog.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaDetails {
    pub anime: Anime,
    pub external_links: Vec<ExternalLink>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub current_page: u32,
    pub has_next_page: bool,
    pub total: Option<u32>,
}

/// One scheduled episode airing.
#[derive(Clone, Debug, PartialEq)]
pub struct AiringEntry {
    /// AniList airing schedule id.
    pub id: u64,
    pub media_id: AnimeId,
    pub episode: u32,
    /// Unix seconds.
    pub airing_at: i64,
    /// Card-sized media, present when requested (`with_media`).
    pub anime: Option<Anime>,
}

/// Full list download.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FullList {
    pub items: Vec<ListItem>,
}
