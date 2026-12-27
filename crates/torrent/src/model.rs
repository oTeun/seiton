//! Domain model (spec section 3): feed items, examined items, anime views and enums.
//! Plain data, serde derives, no IO. Times are unix seconds (UTC) like the rest of Seiton.

use seiton_core::{AiringStatus, FuzzyDate, ListStatus, MediaFormat};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

/// AniList media id (`seiton_core::AnimeId`).
pub use seiton_core::AnimeId as MediaId;

/// Feed source kind; selects the per-source extractor (5.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    NyaaSi,
    NekoBt,
    AnimeTosho,
    SubsPlease,
    TokyoTosho,
    AniDex,
    Generic,
}

impl SourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SourceKind::NyaaSi => "nyaa_si",
            SourceKind::NekoBt => "neko_bt",
            SourceKind::AnimeTosho => "anime_tosho",
            SourceKind::SubsPlease => "subs_please",
            SourceKind::TokyoTosho => "tokyo_tosho",
            SourceKind::AniDex => "ani_dex",
            SourceKind::Generic => "generic",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            SourceKind::NyaaSi => "Nyaa",
            SourceKind::NekoBt => "NekoBT",
            SourceKind::AnimeTosho => "AnimeTosho",
            SourceKind::SubsPlease => "SubsPlease",
            SourceKind::TokyoTosho => "TokyoTosho",
            SourceKind::AniDex => "AniDex",
            SourceKind::Generic => "Generic RSS",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        [
            SourceKind::NyaaSi,
            SourceKind::NekoBt,
            SourceKind::AnimeTosho,
            SourceKind::SubsPlease,
            SourceKind::TokyoTosho,
            SourceKind::AniDex,
            SourceKind::Generic,
        ]
        .into_iter()
        .find(|k| k.as_str() == s)
    }
}

/// A configured feed (built-in preset or custom URL).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedSource {
    /// `nyaa`, `nekobt`, `animetosho`, `subsplease`, `tokyotosho`, `anidex` or `custom:<id>`.
    pub id: String,
    pub name: String,
    /// `None` = detect from the channel link / request host (5.2).
    pub kind: Option<SourceKind>,
    pub latest_url: String,
    /// Search template containing `%title%` (6.3).
    pub search_url: Option<String>,
    pub enabled: bool,
    pub builtin: bool,
    pub position: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RssCategory {
    pub domain: String,
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RssEnclosure {
    pub url: String,
    pub length: String,
    pub mime: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RssGuid {
    pub value: String,
    /// Defaults to true when the attribute is absent.
    pub is_permalink: bool,
}

/// One `<item>` as parsed from RSS, before source-specific extraction.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawItem {
    pub title: String,
    pub link: String,
    pub description: String,
    pub author: String,
    pub comments: String,
    pub pub_date: String,
    pub category: Option<RssCategory>,
    pub enclosure: Option<RssEnclosure>,
    pub guid: Option<RssGuid>,
    /// Namespaced children (`nyaa:seeders` ...), prefix kept literally.
    pub ns: BTreeMap<String, String>,
}

/// Parsed RSS channel.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawFeed {
    pub title: String,
    pub link: String,
    pub description: String,
    pub items: Vec<RawItem>,
}

/// Torrent category; also the UI group order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum TorrentCategory {
    Anime,
    Batch,
    Other,
}

impl TorrentCategory {
    /// `"Anime"`, `"Batch"`, `"Other"` (filter element value and UI label).
    pub fn label(self) -> &'static str {
        match self {
            TorrentCategory::Anime => "Anime",
            TorrentCategory::Batch => "Batch",
            TorrentCategory::Other => "Other",
        }
    }
}

/// An item after source extraction (what the UI shows).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentItem {
    /// Stable id (5.7): info hash when known, else sha1 of source + guid/link/title.
    pub key: String,
    pub source_id: String,
    pub title: String,
    /// `.torrent` URL or `magnet:`.
    pub link: String,
    pub info_link: Option<String>,
    pub magnet: Option<String>,
    /// Lowercase 40-hex.
    pub info_hash: Option<String>,
    /// Bytes, 0 = unknown.
    pub size: u64,
    pub seeders: Option<u32>,
    pub leechers: Option<u32>,
    pub downloads: Option<u32>,
    /// Unix seconds.
    pub pub_date: Option<i64>,
    pub pub_date_raw: String,
    /// Tidied description (5.5).
    pub description: String,
    pub feed_category: String,
    pub hint_category: Option<TorrentCategory>,
    pub extra: BTreeMap<String, String>,
    pub guid: Option<RssGuid>,
}

impl TorrentItem {
    /// Taiga `FeedItem::operator==` (5.7).
    pub fn same_item(&self, other: &TorrentItem) -> bool {
        if let (Some(a), Some(b)) = (&self.guid, &other.guid)
            && a.is_permalink
            && b.is_permalink
            && (!a.value.is_empty() || !b.value.is_empty())
        {
            return a.value == b.value;
        }
        if !self.link.is_empty() || !other.link.is_empty() {
            return self.link == other.link;
        }
        if !self.title.is_empty() || !other.title.is_empty() {
            return self.title == other.title;
        }
        false
    }

    /// Payload for a client: the magnet when present, else the link.
    pub fn magnet_or_link(&self) -> &str {
        self.magnet.as_deref().unwrap_or(&self.link)
    }
}

/// Selection state of an examined item.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ItemState {
    #[default]
    Blank,
    DiscardedNormal,
    DiscardedInactive,
    DiscardedHidden,
    Selected,
}

impl ItemState {
    pub fn is_discarded(self) -> bool {
        matches!(
            self,
            ItemState::DiscardedNormal | ItemState::DiscardedInactive | ItemState::DiscardedHidden
        )
    }
    /// Sort priority, lower first.
    pub fn priority(self) -> u8 {
        match self {
            ItemState::Selected => 0,
            ItemState::Blank => 1,
            ItemState::DiscardedNormal => 2,
            ItemState::DiscardedInactive => 3,
            ItemState::DiscardedHidden => 4,
        }
    }
}

/// Projection of the habari parse of a torrent title (7.1).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedRelease {
    pub title: String,
    pub formatted_title: String,
    pub release_group: String,
    pub video_resolution: String,
    pub video_terms: Vec<String>,
    pub audio_terms: Vec<String>,
    pub source_terms: Vec<String>,
    pub episode_numbers: Vec<u32>,
    pub episode_alt: Vec<u32>,
    pub volume_numbers: Vec<u32>,
    pub season_numbers: Vec<u32>,
    pub part_numbers: Vec<u32>,
    pub release_version: u32,
    pub release_information: Vec<String>,
    pub anime_type: Vec<String>,
    pub file_name: String,
    pub file_extension: String,
    pub file_checksum: String,
    pub episode_title: String,
    pub year: Option<u32>,
    pub language: Vec<String>,
    pub subtitles: Vec<String>,
}

fn nums(v: &[String]) -> Vec<u32> {
    v.iter()
        .filter_map(|s| {
            let s = s.split_once('.').map_or(s.as_str(), |(a, _)| a);
            s.trim().parse::<u32>().ok()
        })
        .collect()
}

impl ParsedRelease {
    pub fn parse(title: &str) -> Self {
        Self::from_metadata(&seiton_parse::parse(title))
    }

    pub fn from_metadata(m: &seiton_parse::Metadata) -> Self {
        ParsedRelease {
            title: m.title.clone(),
            formatted_title: m.formatted_title.clone(),
            release_group: m.release_group.clone(),
            video_resolution: m.video_resolution.clone(),
            video_terms: m.video_term.clone(),
            audio_terms: m.audio_term.clone(),
            source_terms: m.source.clone(),
            episode_numbers: nums(&m.episode_number),
            episode_alt: nums(&m.episode_number_alt),
            volume_numbers: nums(&m.volume_number),
            season_numbers: nums(&m.season_number),
            part_numbers: nums(&m.part_number),
            release_version: nums(&m.release_version).first().copied().unwrap_or(1),
            release_information: m.release_information.clone(),
            anime_type: m.anime_type.clone(),
            file_name: m.file_name.clone(),
            file_extension: m.file_extension.clone(),
            file_checksum: m.file_checksum.clone(),
            episode_title: m.episode_title.clone(),
            year: m.year.trim().parse().ok(),
            language: m.language.clone(),
            subtitles: m.subtitles.clone(),
        }
    }

    /// `(first, last)` episode numbers, `(0, 0)` when none.
    pub fn episode_range(&self) -> (u32, u32) {
        match (self.episode_numbers.first(), self.episode_numbers.last()) {
            (Some(&a), Some(&b)) => (a, b),
            _ => (0, 0),
        }
    }
    pub fn episode_low(&self) -> u32 {
        self.episode_range().0
    }
    pub fn episode_high(&self) -> u32 {
        self.episode_range().1
    }
    pub fn is_episode_range(&self) -> bool {
        let (a, b) = self.episode_range();
        self.episode_numbers.len() >= 2 && b > a
    }
    /// Video terms joined with single spaces.
    pub fn video_terms_text(&self) -> String {
        self.video_terms.join(" ")
    }
    /// File name with extension.
    pub fn file_name_with_extension(&self) -> String {
        if self.file_extension.is_empty() {
            self.file_name.clone()
        } else {
            format!("{}.{}", self.file_name, self.file_extension)
        }
    }
}

/// One step of the filter decision trace (8.9).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilterTrace {
    pub filter_id: i64,
    pub filter_name: String,
    pub matched: bool,
    pub resulting_state: ItemState,
    pub note: String,
}

/// What last decided an item's state (#165): kept for every item, unlike the optional trace, so
/// the Feed and the automatic downloads can say why without re-running the filters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decision {
    /// The filter that last changed the state (`id` 0 = not stored).
    Filter { id: i64, name: String },
    /// Already downloaded or discarded (7.7).
    Archived,
    /// Another release of this episode is selected (7.7a).
    OtherRelease,
    /// Another release of this episode is selected because this Rank filter put it higher
    /// (#194).
    RankedLower { id: i64, name: String },
    /// Checked or unchecked by hand in this session (7.8).
    Marked,
}

/// An item after examination (7).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExaminedItem {
    pub item: TorrentItem,
    pub parsed: ParsedRelease,
    pub media_id: Option<MediaId>,
    /// Relative episode range after identification/redirect.
    pub episode: Option<(u32, u32)>,
    pub category: TorrentCategory,
    pub new_episode: bool,
    pub state: ItemState,
    pub trace: Vec<FilterTrace>,
    /// `None` = no filter matched (Blank) or filters are off.
    #[serde(default)]
    pub decision: Option<Decision>,
}

impl ExaminedItem {
    pub fn discard(&mut self, option: crate::filter::DiscardOption) {
        use crate::filter::DiscardOption::*;
        self.state = match option {
            Default => ItemState::DiscardedNormal,
            Deactivate => ItemState::DiscardedInactive,
            Hide => ItemState::DiscardedHidden,
        };
    }
    /// Episode range used by filters and the UI: identified range, else parsed.
    pub fn episode_range(&self) -> (u32, u32) {
        self.episode.unwrap_or_else(|| self.parsed.episode_range())
    }
    pub fn key(&self) -> &str {
        &self.item.key
    }
}

/// A feed or search result as shown on the Torrents page.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExaminedFeed {
    pub source_id: String,
    /// Search query (None = latest feed).
    pub query: Option<String>,
    pub channel_title: String,
    pub fetched_at: Option<i64>,
    pub from_cache: bool,
    /// Error of the last attempt (the cached list stays visible).
    pub error: Option<String>,
    pub items: Vec<ExaminedItem>,
}

impl ExaminedFeed {
    pub fn marked(&self) -> impl Iterator<Item = &ExaminedItem> {
        self.items.iter().filter(|i| i.state == ItemState::Selected)
    }
    pub fn find(&self, key: &str) -> Option<&ExaminedItem> {
        self.items.iter().find(|i| i.item.key == key)
    }
}

// ---- anime enums (3.2), frozen numeric values ------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum MyStatus {
    #[default]
    NotInList = 0,
    Watching = 1,
    Completed = 2,
    OnHold = 3,
    Dropped = 4,
    PlanToWatch = 5,
}

impl MyStatus {
    pub fn from_list(status: Option<ListStatus>) -> Self {
        match status {
            None => MyStatus::NotInList,
            Some(ListStatus::Current | ListStatus::Repeating) => MyStatus::Watching,
            Some(ListStatus::Completed) => MyStatus::Completed,
            Some(ListStatus::Paused) => MyStatus::OnHold,
            Some(ListStatus::Dropped) => MyStatus::Dropped,
            Some(ListStatus::Planning) => MyStatus::PlanToWatch,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            MyStatus::NotInList => "Not in list",
            MyStatus::Watching => "Watching",
            MyStatus::Completed => "Completed",
            MyStatus::OnHold => "Paused",
            MyStatus::Dropped => "Dropped",
            MyStatus::PlanToWatch => "Planning",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum SeriesStatus {
    #[default]
    Unknown = 0,
    FinishedAiring = 1,
    Airing = 2,
    NotYetAired = 3,
}

impl SeriesStatus {
    /// D-1: CANCELLED counts as finished, HIATUS as airing.
    pub fn from_anilist(s: Option<AiringStatus>) -> Self {
        match s {
            None => SeriesStatus::Unknown,
            Some(AiringStatus::Releasing | AiringStatus::Hiatus) => SeriesStatus::Airing,
            Some(AiringStatus::Finished | AiringStatus::Cancelled) => SeriesStatus::FinishedAiring,
            Some(AiringStatus::NotYetReleased) => SeriesStatus::NotYetAired,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            SeriesStatus::Unknown => "Unknown",
            SeriesStatus::FinishedAiring => "Finished",
            SeriesStatus::Airing => "Airing",
            SeriesStatus::NotYetAired => "Not yet aired",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum SeriesType {
    #[default]
    Unknown = 0,
    Tv = 1,
    Ova = 2,
    Movie = 3,
    Special = 4,
    Ona = 5,
    Music = 6,
}

impl SeriesType {
    pub fn from_format(f: Option<MediaFormat>) -> Self {
        match f {
            None => SeriesType::Unknown,
            Some(MediaFormat::Tv | MediaFormat::TvShort) => SeriesType::Tv,
            Some(MediaFormat::Movie) => SeriesType::Movie,
            Some(MediaFormat::Special) => SeriesType::Special,
            Some(MediaFormat::Ova) => SeriesType::Ova,
            Some(MediaFormat::Ona) => SeriesType::Ona,
            Some(MediaFormat::Music) => SeriesType::Music,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            SeriesType::Unknown => "Unknown",
            SeriesType::Tv => "TV",
            SeriesType::Ova => "OVA",
            SeriesType::Movie => "Movie",
            SeriesType::Special => "Special",
            SeriesType::Ona => "ONA",
            SeriesType::Music => "Music",
        }
    }
}

/// Read-only view of an anime and the user's entry (what examine, filters and rules need).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AnimeView {
    pub id: MediaId,
    /// Per title-language setting.
    pub preferred_title: String,
    pub romaji_title: String,
    pub english_title: String,
    pub native_title: String,
    /// AniList synonyms.
    pub synonyms: Vec<String>,
    /// The user's synonyms.
    pub user_synonyms: Vec<String>,
    /// MEDIA-13 search title override.
    pub search_title_override: Option<String>,
    /// Taiga "use alternative": search with the first user synonym.
    pub use_first_synonym_for_search: bool,
    pub my_status: MyStatus,
    pub list_status: Option<ListStatus>,
    pub airing_status: SeriesStatus,
    pub series_type: SeriesType,
    pub format: Option<MediaFormat>,
    pub status: Option<AiringStatus>,
    pub episode_count: Option<u32>,
    pub next_airing_episode: Option<u32>,
    pub date_start: FuzzyDate,
    pub date_end: FuzzyDate,
    pub notes: String,
    pub last_watched: u32,
    /// User score 0-100 (0 = none).
    pub score: u8,
    pub folder: Option<PathBuf>,
    pub cover_url: Option<String>,
    pub is_adult: bool,
}

impl AnimeView {
    /// Seanime `GetCurrentEpisodeCount`.
    pub fn current_episode_count(&self) -> Option<u32> {
        match self.next_airing_episode {
            Some(n) if n > 0 => Some(n - 1),
            _ => self.episode_count,
        }
    }
    pub fn in_list(&self) -> bool {
        self.my_status != MyStatus::NotInList
    }
    pub fn is_movie_or_single_episode(&self) -> bool {
        self.format == Some(MediaFormat::Movie) || self.episode_count == Some(1)
    }
    /// Romaji, english, native, synonyms (non-empty).
    pub fn all_titles(&self) -> Vec<String> {
        [&self.romaji_title, &self.english_title, &self.native_title]
            .into_iter()
            .chain(&self.synonyms)
            .chain(&self.user_synonyms)
            .filter(|s| !s.is_empty())
            .cloned()
            .collect()
    }
    /// Title used for feed searches (6.3, D-13: romaji, never the display language).
    pub fn search_title(&self) -> String {
        if let Some(t) = self
            .search_title_override
            .as_ref()
            .filter(|t| !t.trim().is_empty())
        {
            return t.clone();
        }
        if self.use_first_synonym_for_search
            && let Some(s) = self.user_synonyms.first()
        {
            return s.clone();
        }
        if !self.romaji_title.is_empty() {
            self.romaji_title.clone()
        } else {
            self.preferred_title.clone()
        }
    }
    /// Taiga `IsEpisodeAvailable` input clamp: numbers < 1 count as 1.
    pub fn is_valid_episode(&self, n: u32) -> bool {
        !matches!(self.episode_count, Some(c) if c > 0 && n > c)
    }
}

/// Anime and library data for examine/filters/rules.
pub trait AnimeLookup {
    fn anime(&self, id: MediaId) -> Option<&AnimeView>;
    /// Ids in the user's list.
    fn list_ids(&self) -> Vec<MediaId>;
    /// Library index (LIBR-05): false when unknown.
    fn is_episode_available(&self, id: MediaId, episode: u32) -> bool;
    /// Every main episode present in the library for `id`.
    fn available_episodes(&self, id: MediaId) -> Vec<u32> {
        let _ = id;
        Vec::new()
    }
}

/// What the service knows of the local library; the app sets it after every index.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LibraryInfo {
    /// Main episodes present per anime (7.2 LocalEpisodeAvailable).
    pub available: HashMap<MediaId, HashSet<u32>>,
    /// The folder the library scan found per anime.
    pub folders: HashMap<MediaId, PathBuf>,
    /// The library folders in settings order; new anime download into the first (#172).
    pub roots: Vec<PathBuf>,
}

/// HashMap-backed [`AnimeLookup`] (built from the store by the service; hand-built in tests).
#[derive(Clone, Debug, Default)]
pub struct SnapshotLookup {
    pub anime: HashMap<MediaId, AnimeView>,
    pub available: HashMap<MediaId, HashSet<u32>>,
}

impl SnapshotLookup {
    pub fn insert(&mut self, v: AnimeView) {
        self.anime.insert(v.id, v);
    }
}

impl AnimeLookup for SnapshotLookup {
    fn anime(&self, id: MediaId) -> Option<&AnimeView> {
        self.anime.get(&id)
    }
    fn list_ids(&self) -> Vec<MediaId> {
        let mut v: Vec<MediaId> = self
            .anime
            .values()
            .filter(|a| a.in_list())
            .map(|a| a.id)
            .collect();
        v.sort();
        v
    }
    fn is_episode_available(&self, id: MediaId, episode: u32) -> bool {
        self.available
            .get(&id)
            .is_some_and(|s| s.contains(&episode.max(1)))
    }
    fn available_episodes(&self, id: MediaId) -> Vec<u32> {
        let mut v: Vec<u32> = self
            .available
            .get(&id)
            .map(|s| s.iter().copied().collect())
            .unwrap_or_default();
        v.sort_unstable();
        v
    }
}

/// Archive membership for the examine step (7.7).
pub trait ArchiveLookup {
    fn contains(&self, title: &str) -> bool;
    fn contains_hash(&self, hash: &str) -> bool;
}

/// In-memory archive set.
#[derive(Clone, Debug, Default)]
pub struct ArchiveSet {
    pub titles: HashSet<String>,
    pub hashes: HashSet<String>,
}

impl ArchiveLookup for ArchiveSet {
    fn contains(&self, title: &str) -> bool {
        self.titles.contains(title)
    }
    fn contains_hash(&self, hash: &str) -> bool {
        self.hashes.contains(&hash.to_ascii_lowercase())
    }
}
