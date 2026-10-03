//! GraphQL documents. Only fields Seiton uses are requested.

/// Fields shared by list, search and details queries (Taiga `MediaFields` plus what matching and
/// the details dialog need: relations edges, banner, adult flag, season, mean score).
macro_rules! media_fields {
    () => {
        r#"
id
idMal
title { romaji(stylised: true) english(stylised: true) native(stylised: true) userPreferred }
synonyms
format
status
episodes
duration
season
seasonYear
startDate { year month day }
endDate { year month day }
genres
tags { name isMediaSpoiler }
studios { edges { isMain node { name } } }
description
countryOfOrigin
coverImage { extraLarge }
bannerImage
averageScore
meanScore
popularity
isAdult
trailer { id site }
nextAiringEpisode { airingAt episode }
relations { edges { relationType(version: 2) node { id type format status title { userPreferred } } } }
siteUrl
updatedAt
"#
    };
}

/// Lighter media block for schedule pages (no description, tags, studios or relations).
macro_rules! media_card_fields {
    () => {
        r#"
id
idMal
title { romaji(stylised: true) english(stylised: true) native(stylised: true) userPreferred }
synonyms
format
status
episodes
duration
season
seasonYear
startDate { year month day }
endDate { year month day }
genres
countryOfOrigin
coverImage { extraLarge }
averageScore
popularity
isAdult
nextAiringEpisode { airingAt episode }
siteUrl
"#
    };
}

macro_rules! list_fields {
    () => {
        r#"
id
status
score(format: POINT_100)
progress
repeat
private
notes
startedAt { year month day }
completedAt { year month day }
updatedAt
"#
    };
}

pub const VIEWER: &str =
    "query Viewer { Viewer { id name avatar { large medium } mediaListOptions { scoreFormat } } }";

/// Full anime list. `chunk`/`perChunk` paginate very large lists; pass `userId` or `userName`.
pub const MEDIA_LIST_COLLECTION: &str = concat!(
    "query MediaListCollection($userId: Int, $userName: String, $chunk: Int, $perChunk: Int) {
  MediaListCollection(userId: $userId, userName: $userName, type: ANIME, chunk: $chunk, perChunk: $perChunk) {
    hasNextChunk
    lists {
      isCustomList
      entries {",
    list_fields!(),
    "media {",
    media_fields!(),
    "}
      }
    }
  }
}"
);

/// One list entry by media id (used to learn the entry id before a delete).
pub const MEDIA_LIST_ENTRY: &str = concat!(
    "query MediaListEntry($userId: Int, $mediaId: Int) {
  MediaList(userId: $userId, mediaId: $mediaId, type: ANIME) {",
    list_fields!(),
    "media { id }
  }
}"
);

/// Complete details for the dialog (adds external links; includes relations).
pub const MEDIA_DETAILS: &str = concat!(
    "query Media($id: Int) {
  Media(id: $id, type: ANIME) {",
    media_fields!(),
    "externalLinks { site url type }
  }
}"
);

pub const SEARCH_MEDIA: &str = concat!(
    "query SearchMedia($page: Int, $perPage: Int, $search: String, $season: MediaSeason, $seasonYear: Int,
  $formatIn: [MediaFormat], $statusIn: [MediaStatus], $genreIn: [String], $tagIn: [String],
  $averageScoreGreater: Int, $isAdult: Boolean, $sort: [MediaSort]) {
  Page(page: $page, perPage: $perPage) {
    pageInfo { total currentPage hasNextPage }
    media(type: ANIME, search: $search, season: $season, seasonYear: $seasonYear, format_in: $formatIn,
          status_in: $statusIn, genre_in: $genreIn, tag_in: $tagIn,
          averageScore_greater: $averageScoreGreater, isAdult: $isAdult, sort: $sort) {",
    media_fields!(),
    "}
  }
}"
);

/// Airing schedule window. `mediaIds` limits to given media (omit for all airing anime);
/// `withMedia` embeds a card-sized media block for cache upserts.
pub const AIRING_SCHEDULE: &str = concat!(
    "query AiringSchedule($page: Int, $perPage: Int, $mediaIds: [Int], $from: Int, $to: Int,
  $notYetAired: Boolean, $sort: [AiringSort], $withMedia: Boolean!) {
  Page(page: $page, perPage: $perPage) {
    pageInfo { currentPage hasNextPage }
    airingSchedules(mediaId_in: $mediaIds, airingAt_greater: $from, airingAt_lesser: $to,
                    notYetAired: $notYetAired, sort: $sort) {
      id
      airingAt
      episode
      mediaId
      media @include(if: $withMedia) {",
    media_card_fields!(),
    "}
    }
  }
}"
);

pub const SAVE_MEDIA_LIST_ENTRY: &str = concat!(
    "mutation SaveMediaListEntry($id: Int, $mediaId: Int, $status: MediaListStatus, $scoreRaw: Int,
  $progress: Int, $repeat: Int, $notes: String, $private: Boolean,
  $startedAt: FuzzyDateInput, $completedAt: FuzzyDateInput) {
  SaveMediaListEntry(id: $id, mediaId: $mediaId, status: $status, scoreRaw: $scoreRaw, progress: $progress,
      repeat: $repeat, notes: $notes, private: $private, startedAt: $startedAt, completedAt: $completedAt) {",
    list_fields!(),
    "media { id }
  }
}"
);

pub const DELETE_MEDIA_LIST_ENTRY: &str =
    "mutation DeleteMediaListEntry($id: Int) { DeleteMediaListEntry(id: $id) { deleted } }";
