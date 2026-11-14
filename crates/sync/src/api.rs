//! The AniList operations the engine needs, as an object-safe trait so tests can substitute a
//! scripted fake for the real [`seiton_anilist::Client`].

use seiton_anilist::{
    AiringEntry, AiringQuery, Client, ListItem, MediaDetails, Page, Result, SearchParams, UserRef,
    Viewer,
};
use seiton_core::{Anime, AnimeId, EntryId, EntryPatch, ListEntry};
pub use seiton_mapping::BoxFuture;

pub trait AniListApi: Send + Sync + 'static {
    /// Replace (or clear) the bearer token used for every request.
    fn set_token(&self, token: Option<String>);
    fn has_token(&self) -> bool;
    /// Cheap reachability check.
    fn probe(&self) -> BoxFuture<'_, bool>;
    fn viewer(&self) -> BoxFuture<'_, Result<Viewer>>;
    /// The account `token` belongs to, without replacing the token in use (#243).
    fn viewer_as(&self, token: String) -> BoxFuture<'_, Result<Viewer>>;
    fn fetch_list(&self, user: UserRef) -> BoxFuture<'_, Result<Vec<ListItem>>>;
    fn media_details(&self, id: AnimeId) -> BoxFuture<'_, Result<MediaDetails>>;
    fn search(&self, params: SearchParams) -> BoxFuture<'_, Result<Page<Anime>>>;
    fn airing_schedule_all(
        &self,
        query: AiringQuery,
        max_pages: u32,
    ) -> BoxFuture<'_, Result<Vec<AiringEntry>>>;
    fn save_entry(
        &self,
        media: AnimeId,
        remote_id: Option<EntryId>,
        patch: EntryPatch,
    ) -> BoxFuture<'_, Result<ListEntry>>;
    fn delete_entry(
        &self,
        user_id: u64,
        media: AnimeId,
        remote_id: Option<EntryId>,
    ) -> BoxFuture<'_, Result<()>>;
}

impl AniListApi for Client {
    fn set_token(&self, token: Option<String>) {
        Client::set_token(self, token);
    }
    fn has_token(&self) -> bool {
        Client::has_token(self)
    }
    fn probe(&self) -> BoxFuture<'_, bool> {
        Box::pin(Client::probe(self))
    }
    fn viewer(&self) -> BoxFuture<'_, Result<Viewer>> {
        Box::pin(Client::viewer(self))
    }
    fn viewer_as(&self, token: String) -> BoxFuture<'_, Result<Viewer>> {
        Box::pin(async move { Client::viewer_as(self, &token).await })
    }
    fn fetch_list(&self, user: UserRef) -> BoxFuture<'_, Result<Vec<ListItem>>> {
        Box::pin(async move { Client::fetch_list(self, &user).await })
    }
    fn media_details(&self, id: AnimeId) -> BoxFuture<'_, Result<MediaDetails>> {
        Box::pin(Client::media_details(self, id))
    }
    fn search(&self, params: SearchParams) -> BoxFuture<'_, Result<Page<Anime>>> {
        Box::pin(async move { Client::search(self, &params).await })
    }
    fn airing_schedule_all(
        &self,
        query: AiringQuery,
        max_pages: u32,
    ) -> BoxFuture<'_, Result<Vec<AiringEntry>>> {
        Box::pin(async move { Client::airing_schedule_all(self, &query, max_pages).await })
    }
    fn save_entry(
        &self,
        media: AnimeId,
        remote_id: Option<EntryId>,
        patch: EntryPatch,
    ) -> BoxFuture<'_, Result<ListEntry>> {
        Box::pin(async move { Client::save_entry(self, media, remote_id, &patch).await })
    }
    fn delete_entry(
        &self,
        user_id: u64,
        media: AnimeId,
        remote_id: Option<EntryId>,
    ) -> BoxFuture<'_, Result<()>> {
        Box::pin(Client::delete_entry(self, user_id, media, remote_id))
    }
}
