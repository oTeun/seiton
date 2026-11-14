//! High-level AniList operations (SYNC-01, SYNC-10, SRCH-01).

use crate::client::{Client, now_unix};
use crate::convert::{
    ListItem, parse_airing_page, parse_list_collection, parse_list_entry, parse_media_details,
    parse_search_page, parse_viewer,
};
use crate::queries;
use crate::types::{AiringEntry, MediaDetails, Page, Viewer};
use crate::vars::{AiringQuery, SearchParams, save_entry_variables};
use crate::{Error, Result};
use seiton_core::{Anime, AnimeId, EntryId, EntryPatch, ListEntry};
use serde_json::json;

/// Whose list to download.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UserRef {
    Id(u64),
    Name(String),
}

const LIST_CHUNK: u32 = 500;
const MAX_CHUNKS: u32 = 100;

impl Client {
    /// Authenticated user: id, name, avatar and score format.
    pub async fn viewer(&self) -> Result<Viewer> {
        let data = self.execute(queries::VIEWER, json!({})).await?;
        parse_viewer(&data)
    }

    /// The account `token` belongs to, without making it the client's token (#243): a login
    /// checks whose token it is before any other request can be sent with it.
    pub async fn viewer_as(&self, token: &str) -> Result<Viewer> {
        let data = self
            .execute_as(queries::VIEWER, json!({}), Some(token.to_owned()))
            .await?;
        parse_viewer(&data)
    }

    /// Download the complete anime list (all statuses, chunked, custom lists skipped).
    pub async fn fetch_list(&self, user: &UserRef) -> Result<Vec<ListItem>> {
        let mut out: Vec<ListItem> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for chunk in 1..=MAX_CHUNKS {
            let mut vars = json!({ "chunk": chunk, "perChunk": LIST_CHUNK });
            match user {
                UserRef::Id(id) => vars["userId"] = json!(id),
                UserRef::Name(n) => vars["userName"] = json!(n),
            }
            let data = self.execute(queries::MEDIA_LIST_COLLECTION, vars).await?;
            let parsed = parse_list_collection(&data, now_unix())?;
            for item in parsed.items {
                if seen.insert(item.entry.anime_id) {
                    out.push(item);
                }
            }
            if !parsed.has_next_chunk {
                break;
            }
        }
        Ok(out)
    }

    /// One user's entry for a media, `None` when it is not on the list.
    pub async fn fetch_list_entry(
        &self,
        user_id: u64,
        media: AnimeId,
    ) -> Result<Option<ListEntry>> {
        match self
            .execute(
                queries::MEDIA_LIST_ENTRY,
                json!({"userId": user_id, "mediaId": media.0}),
            )
            .await
        {
            Ok(data) => Ok(data
                .get("MediaList")
                .filter(|m| !m.is_null())
                .and_then(|m| parse_list_entry(m, Some(media)))),
            Err(Error::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Complete details for the dialog. `Error::NotFound` when the media was removed.
    pub async fn media_details(&self, id: AnimeId) -> Result<MediaDetails> {
        let data = self
            .execute(queries::MEDIA_DETAILS, json!({ "id": id.0 }))
            .await?;
        parse_media_details(&data, now_unix())
    }

    /// Remote search (one page).
    pub async fn search(&self, params: &SearchParams) -> Result<Page<Anime>> {
        let data = self
            .execute(queries::SEARCH_MEDIA, params.variables())
            .await?;
        parse_search_page(&data, now_unix())
    }

    /// Airing schedule (one page).
    pub async fn airing_schedule(&self, query: &AiringQuery) -> Result<Page<AiringEntry>> {
        let data = self
            .execute(queries::AIRING_SCHEDULE, query.variables())
            .await?;
        parse_airing_page(&data, now_unix())
    }

    /// Fetch every page of an airing query (bounded by `max_pages`).
    pub async fn airing_schedule_all(
        &self,
        query: &AiringQuery,
        max_pages: u32,
    ) -> Result<Vec<AiringEntry>> {
        let mut q = query.clone();
        q.page = q.page.max(1);
        let mut out = Vec::new();
        for _ in 0..max_pages.max(1) {
            let page = self.airing_schedule(&q).await?;
            let more = page.has_next_page;
            out.extend(page.items);
            if !more {
                break;
            }
            q.page += 1;
        }
        Ok(out)
    }

    /// Create or update a list entry sending only the fields in `patch`. Returns the entry as
    /// saved on the server (including its id) so the queue can reconcile.
    pub async fn save_entry(
        &self,
        media: AnimeId,
        remote_id: Option<EntryId>,
        patch: &EntryPatch,
    ) -> Result<ListEntry> {
        let vars = save_entry_variables(media, remote_id, patch);
        let data = self.execute(queries::SAVE_MEDIA_LIST_ENTRY, vars).await?;
        data.get("SaveMediaListEntry")
            .filter(|v| !v.is_null())
            .and_then(|v| parse_list_entry(v, Some(media)))
            .ok_or_else(|| Error::Parse("could not parse list entry".into()))
    }

    /// Delete a list entry. A missing entry counts as success. When the entry id is unknown it is
    /// looked up with `user_id` first.
    pub async fn delete_entry(
        &self,
        user_id: u64,
        media: AnimeId,
        remote_id: Option<EntryId>,
    ) -> Result<()> {
        let id = match remote_id {
            Some(id) => id,
            None => match self.fetch_list_entry(user_id, media).await? {
                Some(ListEntry {
                    remote_id: Some(id),
                    ..
                }) => id,
                _ => return Ok(()),
            },
        };
        match self
            .execute(queries::DELETE_MEDIA_LIST_ENTRY, json!({ "id": id.0 }))
            .await
        {
            Ok(_) | Err(Error::NotFound) => Ok(()),
            Err(e) => Err(e),
        }
    }
}
