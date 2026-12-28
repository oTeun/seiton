//! Engine behaviour against a scripted AniList, with tokio's paused clock driving time.

use seiton_anilist::{
    AccessToken, AiringEntry, AiringQuery, Error as ApiError, ListItem, MediaDetails, Page,
    SearchParams, UserRef, Viewer,
};
use seiton_core::{
    AiringStatus, Anime, AnimeId, EntryId, EntryPatch, ListEntry, ListStatus, ScoreFormat, Titles,
};
use seiton_mapping::{BoxFuture, FetchedMapping, MappingError, MappingProvider};
use seiton_store::Store;
use seiton_sync::{
    AniListApi, AuthState, Connectivity, NetworkHint, QueuedEdits, SearchSource, SyncConfig,
    SyncError, SyncEvent, SyncService, TokioClock,
};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;

const T0: i64 = 1_700_000_000;
const VIEWER_ID: u64 = 42;
/// A second AniList account (token "other"), for account switches (#243).
const OTHER_ID: u64 = 43;

/// The account a fake token belongs to.
fn viewer_of(token: Option<&str>) -> Option<Viewer> {
    let (id, name) = match token {
        Some("good") => (VIEWER_ID, "tester"),
        Some("other") => (OTHER_ID, "second"),
        _ => return None,
    };
    Some(Viewer {
        id,
        name: name.into(),
        avatar_url: None,
        score_format: ScoreFormat::Point100,
    })
}

fn token(t: &str) -> AccessToken {
    AccessToken {
        token: t.into(),
        expires_at: None,
    }
}

fn anime(id: u32, title: &str) -> Anime {
    Anime {
        id: AnimeId(id),
        titles: Titles {
            romaji: title.into(),
            ..Default::default()
        },
        episodes: Some(12),
        status: Some(AiringStatus::Finished),
        ..Anime::default()
    }
}

// ---- fake AniList ----------------------------------------------------------------------

#[derive(Default)]
struct Server {
    online: bool,
    token: Option<String>,
    anime: HashMap<AnimeId, Anime>,
    list: HashMap<AnimeId, ListEntry>,
    next_remote: u64,
    /// Errors returned by the next save/delete calls, in order.
    fail: VecDeque<ApiError>,
    /// Call log: "save:<id>", "delete:<id>", "list", "viewer", "details:<id>", "search"...
    calls: Vec<String>,
    /// When set, `save_entry` waits for this before answering.
    gate: Option<Arc<Notify>>,
    airing: Vec<AiringEntry>,
    /// The scoring system set on AniList.
    score_format: ScoreFormat,
}

#[derive(Clone, Default)]
struct FakeApi(Arc<Mutex<Server>>);

impl FakeApi {
    fn with<T>(&self, f: impl FnOnce(&mut Server) -> T) -> T {
        f(&mut self.0.lock().unwrap())
    }
    fn calls(&self) -> Vec<String> {
        self.with(|s| s.calls.clone())
    }
    fn offline() -> ApiError {
        ApiError::Offline("unreachable".into())
    }
}

impl AniListApi for FakeApi {
    fn set_token(&self, token: Option<String>) {
        self.with(|s| s.token = token);
    }
    fn has_token(&self) -> bool {
        self.with(|s| s.token.is_some())
    }
    fn probe(&self) -> BoxFuture<'_, bool> {
        let online = self.with(|s| {
            s.calls.push("probe".into());
            s.online
        });
        Box::pin(async move { online })
    }
    fn viewer(&self) -> BoxFuture<'_, seiton_anilist::Result<Viewer>> {
        let r = self.with(|s| {
            s.calls.push("viewer".into());
            if !s.online {
                return Err(Self::offline());
            }
            viewer_of(s.token.as_deref())
                .map(|v| Viewer {
                    score_format: s.score_format,
                    ..v
                })
                .ok_or_else(|| ApiError::Unauthorized("Invalid token".into()))
        });
        Box::pin(async move { r })
    }
    fn viewer_as(&self, token: String) -> BoxFuture<'_, seiton_anilist::Result<Viewer>> {
        let r = self.with(|s| {
            s.calls.push("viewer".into());
            if !s.online {
                return Err(Self::offline());
            }
            viewer_of(Some(&token)).ok_or_else(|| ApiError::Unauthorized("Invalid token".into()))
        });
        Box::pin(async move { r })
    }
    fn fetch_list(&self, user: UserRef) -> BoxFuture<'_, seiton_anilist::Result<Vec<ListItem>>> {
        let r = self.with(|s| {
            s.calls.push(format!("list:{user:?}"));
            if !s.online {
                return Err(Self::offline());
            }
            let mut v: Vec<ListItem> = s
                .list
                .values()
                .map(|e| ListItem {
                    entry: e.clone(),
                    anime: s.anime[&e.anime_id].clone(),
                })
                .collect();
            v.sort_by_key(|i| i.entry.anime_id);
            Ok(v)
        });
        Box::pin(async move { r })
    }
    fn media_details(&self, id: AnimeId) -> BoxFuture<'_, seiton_anilist::Result<MediaDetails>> {
        let r = self.with(|s| {
            s.calls.push(format!("details:{}", id.0));
            if !s.online {
                return Err(Self::offline());
            }
            s.anime
                .get(&id)
                .cloned()
                .map(|anime| MediaDetails {
                    anime,
                    external_links: vec![],
                })
                .ok_or(ApiError::NotFound)
        });
        Box::pin(async move { r })
    }
    fn search(&self, params: SearchParams) -> BoxFuture<'_, seiton_anilist::Result<Page<Anime>>> {
        let r = self.with(|s| {
            s.calls.push("search".into());
            if !s.online {
                return Err(Self::offline());
            }
            let text = params.text.unwrap_or_default().to_lowercase();
            let mut items: Vec<Anime> = s
                .anime
                .values()
                .filter(|a| a.title_safe().to_lowercase().contains(&text))
                .cloned()
                .collect();
            items.sort_by_key(|a| a.id);
            Ok(Page {
                items,
                current_page: 1,
                has_next_page: false,
                total: None,
            })
        });
        Box::pin(async move { r })
    }
    fn airing_schedule_all(
        &self,
        query: AiringQuery,
        _max_pages: u32,
    ) -> BoxFuture<'_, seiton_anilist::Result<Vec<AiringEntry>>> {
        let r = self.with(|s| {
            s.calls.push("airing".into());
            if !s.online {
                return Err(Self::offline());
            }
            Ok(s.airing
                .iter()
                .filter(|a| query.media_ids.is_empty() || query.media_ids.contains(&a.media_id))
                .filter(|a| query.from.is_none_or(|t| a.airing_at > t))
                .filter(|a| query.to.is_none_or(|t| a.airing_at < t))
                .cloned()
                .collect())
        });
        Box::pin(async move { r })
    }
    fn save_entry(
        &self,
        media: AnimeId,
        remote_id: Option<EntryId>,
        patch: EntryPatch,
    ) -> BoxFuture<'_, seiton_anilist::Result<ListEntry>> {
        let gate = self.with(|s| s.gate.clone());
        let this = self.clone();
        Box::pin(async move {
            this.with(|s| s.calls.push(format!("save:{}", media.0)));
            if let Some(g) = gate {
                g.notified().await;
            }
            this.with(|s| {
                if !s.online {
                    return Err(Self::offline());
                }
                if let Some(e) = s.fail.pop_front() {
                    return Err(e);
                }
                let mut e = s.list.get(&media).cloned().unwrap_or_else(|| {
                    s.next_remote += 1;
                    let mut e = ListEntry::new(media);
                    e.remote_id = Some(EntryId(1000 + s.next_remote));
                    e
                });
                if remote_id.is_some() {
                    assert_eq!(remote_id, e.remote_id, "sent the right entry id");
                }
                patch.apply_to(&mut e);
                s.list.insert(media, e.clone());
                Ok(e)
            })
        })
    }
    fn delete_entry(
        &self,
        user_id: u64,
        media: AnimeId,
        _remote_id: Option<EntryId>,
    ) -> BoxFuture<'_, seiton_anilist::Result<()>> {
        let r = self.with(|s| {
            s.calls.push(format!("delete:{}", media.0));
            assert_eq!(Some(user_id), viewer_of(s.token.as_deref()).map(|v| v.id));
            if !s.online {
                return Err(Self::offline());
            }
            if let Some(e) = s.fail.pop_front() {
                return Err(e);
            }
            s.list.remove(&media);
            Ok(())
        });
        Box::pin(async move { r })
    }
}

#[derive(Default)]
struct FakeMapping {
    calls: AtomicUsize,
}

impl MappingProvider for FakeMapping {
    fn fetch(&self, anilist_id: u32) -> BoxFuture<'_, Result<FetchedMapping, MappingError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if anilist_id == 404 {
                return Err(MappingError::NotFound(anilist_id));
            }
            let raw = r#"{"episodeCount":12,"episodes":{"1":{"episodeNumber":1,"absoluteEpisodeNumber":13}}}"#;
            Ok(FetchedMapping {
                mapping: seiton_mapping::AnimeMapping::from_json(raw).unwrap(),
                raw_json: raw.to_owned(),
            })
        })
    }
}

// ---- harness ---------------------------------------------------------------------------

struct Harness {
    api: FakeApi,
    store: Store,
    svc: SyncService,
    events: async_channel::Receiver<SyncEvent>,
    mapping: Arc<FakeMapping>,
    clock: TokioClock,
}

impl Harness {
    fn new(config: SyncConfig) -> Self {
        let api = FakeApi::default();
        api.with(|s| {
            s.online = true;
            for (id, t) in [
                (1, "Frieren"),
                (2, "Dungeon Meshi"),
                (3, "Kusuriya no Hitorigoto"),
            ] {
                s.anime.insert(AnimeId(id), anime(id, t));
            }
        });
        let store = Store::open_in_memory().unwrap();
        let mapping = Arc::new(FakeMapping::default());
        let clock = TokioClock::new(T0);
        let (svc, events) = SyncService::new(
            store.clone(),
            Arc::new(api.clone()),
            mapping.clone(),
            Arc::new(clock),
            config,
        );
        Harness {
            api,
            store,
            svc,
            events,
            mapping,
            clock,
        }
    }

    fn logged_in(config: SyncConfig) -> Self {
        let h = Self::new(config);
        h.svc.restore_session(Some(AccessToken {
            token: "good".into(),
            expires_at: None,
        }));
        h
    }

    fn start(&self) {
        let svc = self.svc.clone();
        tokio::spawn(async move { svc.run().await });
    }

    fn clock_now(&self) -> i64 {
        use seiton_sync::Clock;
        self.clock.now()
    }

    fn edit(&self, id: u32, f: impl FnOnce(&mut ListEntry)) {
        let mut e = self
            .store
            .get_entry(AnimeId(id))
            .unwrap()
            .filter(|e| !e.pending_delete)
            .unwrap_or_else(|| ListEntry::new(AnimeId(id)));
        f(&mut e);
        if self.store.get_anime(AnimeId(id)).unwrap().is_none() {
            self.store.upsert_anime(&anime(id, "x"), T0).unwrap();
        }
        self.store
            .apply_edit(AnimeId(id), &e, self.clock_now())
            .unwrap();
        self.svc.queue_changed(AnimeId(id));
    }

    fn delete(&self, id: u32) {
        let mut e = self.store.get_entry(AnimeId(id)).unwrap().unwrap();
        e.pending_delete = true;
        self.store
            .apply_edit(AnimeId(id), &e, self.clock_now())
            .unwrap();
        self.svc.queue_changed(AnimeId(id));
    }

    fn drain_events(&self) -> Vec<SyncEvent> {
        let mut v = Vec::new();
        while let Ok(e) = self.events.try_recv() {
            v.push(e);
        }
        v
    }
}

async fn advance(secs: u64) {
    tokio::time::sleep(Duration::from_secs(secs)).await;
    // Let spawned tasks finish their current step.
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

fn saves(h: &Harness) -> Vec<String> {
    h.api
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("save") || c.starts_with("delete"))
        .collect()
}

// ---- tests -----------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn edits_settle_then_push_and_reconcile() {
    let h = Harness::logged_in(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.start();
    h.edit(1, |e| {
        e.status = ListStatus::Current;
        e.progress = 3;
    });
    advance(5).await;
    assert!(saves(&h).is_empty(), "waits for edits to settle");
    // A second edit within the window merges and restarts the settle timer.
    h.edit(1, |e| e.progress = 4);
    advance(8).await;
    assert!(saves(&h).is_empty());
    advance(4).await;
    assert_eq!(saves(&h), ["save:1"]);
    assert_eq!(h.store.queue_len().unwrap(), 0);
    let local = h.store.get_entry(AnimeId(1)).unwrap().unwrap();
    assert_eq!(local.progress, 4);
    assert!(local.remote_id.is_some(), "server id folded back");
    assert_eq!(h.api.with(|s| s.list[&AnimeId(1)].progress), 4);
    assert!(
        h.drain_events()
            .contains(&SyncEvent::QueueChanged { len: 0 })
    );
}

#[tokio::test(start_paused = true)]
async fn offline_queue_survives_and_drains_after_probe() {
    let h = Harness::logged_in(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.api.with(|s| s.online = false);
    h.start();
    h.edit(1, |e| e.progress = 1);
    h.edit(2, |e| e.progress = 2);
    advance(11).await;
    // First send failed offline; the rest waits for connectivity.
    assert_eq!(saves(&h), ["save:1"]);
    assert_eq!(h.svc.connectivity(), Connectivity::Offline);
    assert_eq!(h.store.queue_len().unwrap(), 2);
    // Offline is waiting, not a failure: no error is recorded on the item.
    let q = h.store.queue_item(AnimeId(1)).unwrap().unwrap();
    assert_eq!((q.last_error, q.attempts), (None, 0));

    // Probes back off: 15 s, then 30 s. Come back online in between.
    advance(20).await; // probe at +15 failed
    h.api.with(|s| s.online = true);
    advance(40).await; // probe at +45 succeeds, queue drains
    assert_eq!(h.svc.connectivity(), Connectivity::Online);
    assert_eq!(saves(&h), ["save:1", "save:1", "save:2"]);
    assert_eq!(h.store.queue_len().unwrap(), 0);
    let ev = h.drain_events();
    assert!(ev.contains(&SyncEvent::Connectivity(Connectivity::Offline)));
    assert!(ev.contains(&SyncEvent::Connectivity(Connectivity::Online)));
}

#[tokio::test(start_paused = true)]
async fn os_network_hint_probes_at_once() {
    let h = Harness::logged_in(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.start();
    advance(1).await;
    let probes = |h: &Harness| h.api.calls().iter().filter(|c| *c == "probe").count();

    // DATA-09: the OS reports the network gone; a probe confirms it without waiting for a
    // request to fail.
    h.api.with(|s| s.online = false);
    h.svc.network_hint(NetworkHint::Down);
    advance(1).await;
    assert_eq!(h.svc.connectivity(), Connectivity::Offline);
    assert_eq!(probes(&h), 1);

    // Back up: probe at once instead of waiting out the 15 s backoff, then push the queue.
    h.edit(1, |e| e.progress = 1);
    h.api.with(|s| s.online = true);
    h.svc.network_hint(NetworkHint::Up);
    advance(1).await;
    assert_eq!(h.svc.connectivity(), Connectivity::Online);
    assert_eq!(probes(&h), 2);
    advance(15).await;
    assert_eq!(saves(&h), ["save:1"]);

    // Only a hint: when the probe still gets through, nothing changes.
    h.svc.network_hint(NetworkHint::Down);
    advance(1).await;
    assert_eq!(probes(&h), 3);
    assert_eq!(h.svc.connectivity(), Connectivity::Online);
    let ev = h.drain_events();
    assert!(ev.contains(&SyncEvent::Connectivity(Connectivity::Offline)));
    assert!(ev.contains(&SyncEvent::Connectivity(Connectivity::Online)));
}

#[tokio::test(start_paused = true)]
async fn push_before_pull() {
    let h = Harness::logged_in(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    // Server has anime 3 on the list; locally anime 1 is edited.
    h.api.with(|s| {
        let mut e = ListEntry::new(AnimeId(3));
        e.remote_id = Some(EntryId(7));
        e.status = ListStatus::Completed;
        s.list.insert(AnimeId(3), e);
    });
    h.start();
    h.edit(1, |e| e.progress = 5);
    h.svc.synchronize();
    advance(1).await;
    // The edit is still settling: nothing pulled yet.
    assert!(!h.api.calls().iter().any(|c| c.starts_with("list")));
    advance(15).await;
    let calls: Vec<String> = h
        .api
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("save") || c.starts_with("list"))
        .collect();
    assert_eq!(calls, ["save:1", format!("list:Id({VIEWER_ID})").as_str()]);
    let ids: Vec<u32> = h
        .store
        .list_entries()
        .unwrap()
        .iter()
        .map(|e| e.anime_id.0)
        .collect();
    assert_eq!(ids, [1, 3]);
}

#[tokio::test(start_paused = true)]
async fn permanent_errors_skip_rate_limits_stop() {
    let h = Harness::logged_in(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.api.with(|s| {
        s.fail
            .push_back(ApiError::GraphQL("Validation error: bad score".into()));
        s.fail.push_back(ApiError::RateLimited {
            retry_after: Some(Duration::from_secs(60)),
        });
    });
    h.start();
    h.edit(1, |e| e.progress = 1);
    h.edit(2, |e| e.progress = 1);
    h.edit(3, |e| e.progress = 1);
    advance(11).await;
    // 1 rejected (kept, never retried by itself), 2 rate limited (pass stops), 3 not tried yet.
    assert_eq!(saves(&h), ["save:1", "save:2"]);
    let q = h.store.queue_item(AnimeId(1)).unwrap().unwrap();
    assert_eq!(q.attempts, 1);
    assert!(q.last_error.unwrap().contains("bad score"));
    assert!(h.drain_events().iter().any(|e| matches!(
        e,
        SyncEvent::UpdateFailed {
            anime_id: AnimeId(1),
            ..
        }
    )));
    // After the rate-limit wait 2 and 3 go through; 1 is stuck (#55) and stays queued.
    advance(61).await;
    assert_eq!(saves(&h), ["save:1", "save:2", "save:2", "save:3"]);
    advance(600).await;
    assert_eq!(saves(&h).len(), 4, "a rejected edit is not retried");
    assert_eq!(h.store.queue_len().unwrap(), 1);
    assert!(
        h.store
            .queue_item(AnimeId(1))
            .unwrap()
            .unwrap()
            .failed_permanently
    );
}

fn on_server(id: u32, progress: u32) -> ListEntry {
    let mut e = ListEntry::new(AnimeId(id));
    e.remote_id = Some(EntryId(100 + id as u64));
    e.status = ListStatus::Current;
    e.progress = progress;
    e
}

fn pulled(h: &Harness) -> usize {
    h.api
        .calls()
        .iter()
        .filter(|c| c.starts_with("list"))
        .count()
}

#[tokio::test(start_paused = true)]
async fn rejected_edit_does_not_block_the_pull() {
    let h = Harness::logged_in(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.api.with(|s| {
        s.list.insert(AnimeId(1), on_server(1, 4));
    });
    h.start();
    h.svc.synchronize();
    advance(1).await;
    assert_eq!(pulled(&h), 1);
    assert_eq!(h.store.get_entry(AnimeId(1)).unwrap().unwrap().progress, 4);

    // AniList refuses the next edit for good (#55).
    h.api.with(|s| {
        s.fail
            .push_back(ApiError::GraphQL("Validation error: bad score".into()))
    });
    h.edit(1, |e| e.progress = 5);
    advance(11).await;
    assert_eq!(saves(&h), ["save:1"]);
    let ev = h.drain_events();
    let failed = ev.iter().position(|e| {
        matches!(
            e,
            SyncEvent::UpdateFailed {
                anime_id: AnimeId(1),
                ..
            }
        )
    });
    // The queue views re-read after the failure is stored (#125 review).
    let requeued = ev
        .iter()
        .rposition(|e| *e == SyncEvent::QueueChanged { len: 1 });
    assert!(failed.is_some() && requeued > failed, "{ev:?}");
    assert!(
        h.store
            .queue_item(AnimeId(1))
            .unwrap()
            .unwrap()
            .failed_permanently
    );
    advance(600).await;
    assert_eq!(saves(&h), ["save:1"], "not retried automatically");

    // The pull is not held back: changes made elsewhere arrive, and AniList's version
    // replaces the rejected edit.
    h.api.with(|s| {
        s.list.insert(AnimeId(2), on_server(2, 7));
    });
    h.svc.synchronize();
    advance(1).await;
    assert_eq!(pulled(&h), 2);
    let progress = |id: u32| h.store.get_entry(AnimeId(id)).unwrap().map(|e| e.progress);
    assert_eq!(progress(1), Some(4), "AniList wins");
    assert_eq!(progress(2), Some(7));
    assert_eq!(h.store.queue_len().unwrap(), 0);
    assert!(
        h.drain_events()
            .contains(&SyncEvent::QueueChanged { len: 0 })
    );
}

/// An edit that failed through no fault of its own still holds the pull back until it is
/// sent (push before pull).
async fn retryable_failure_holds_the_pull(error: ApiError) {
    let h = Harness::logged_in(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.api.with(|s| s.fail.push_back(error));
    h.start();
    h.edit(1, |e| e.progress = 1);
    h.svc.synchronize();
    advance(11).await;
    assert_eq!(saves(&h), ["save:1"]);
    assert_eq!(pulled(&h), 0, "the pull waits for the queue");
    assert_eq!(h.store.queue_len().unwrap(), 1);
    advance(300).await;
    assert_eq!(saves(&h), ["save:1", "save:1"]);
    assert_eq!(pulled(&h), 1);
    assert_eq!(h.store.queue_len().unwrap(), 0);
}

#[tokio::test(start_paused = true)]
async fn offline_failure_still_blocks_the_pull() {
    retryable_failure_holds_the_pull(FakeApi::offline()).await;
}

#[tokio::test(start_paused = true)]
async fn rate_limit_still_blocks_the_pull() {
    retryable_failure_holds_the_pull(ApiError::RateLimited {
        retry_after: Some(Duration::from_secs(60)),
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn server_trouble_still_blocks_the_pull() {
    retryable_failure_holds_the_pull(ApiError::Server {
        status: 502,
        message: "Bad gateway".into(),
    })
    .await;
}

/// #370: AniList suspends its API with a 403 and a GraphQL message. The edit survives that.
#[tokio::test(start_paused = true)]
async fn suspended_api_still_blocks_the_pull() {
    let info = seiton_anilist::ResponseInfo {
        status: 403,
        ..Default::default()
    };
    let body = r#"{"errors":[{"message":"The AniList API has been temporarily disabled"}]}"#;
    retryable_failure_holds_the_pull(
        seiton_anilist::classify_response(&info, body, 0).unwrap_err(),
    )
    .await;
}

// A reply that is not AniList's (a captive portal's login page) is no verdict on the change:
// the edit is kept and retried, not reverted by the next pull (#55).
#[tokio::test(start_paused = true)]
async fn unreadable_reply_still_blocks_the_pull() {
    retryable_failure_holds_the_pull(ApiError::Parse("<html>Hotel Wi-Fi login</html>".into()))
        .await;
}

#[tokio::test(start_paused = true)]
async fn expired_token_pauses_the_queue() {
    let h = Harness::logged_in(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.api
        .with(|s| s.fail.push_back(ApiError::Unauthorized("expired".into())));
    h.start();
    h.edit(1, |e| e.progress = 1);
    advance(11).await;
    assert_eq!(h.svc.auth_state(), AuthState::Expired("expired".into()));
    advance(600).await;
    assert_eq!(saves(&h), ["save:1"], "no retries until re-authorized");
    assert_eq!(h.store.queue_len().unwrap(), 1);

    // Re-authorize: the queue resumes.
    h.svc.login(token("good"), QueuedEdits::Ask).await.unwrap();
    advance(1).await;
    // Still inside its 5 min retry window from the failure? No: 600 s passed.
    assert_eq!(h.store.queue_len().unwrap(), 0);
    assert_eq!(h.svc.auth_state(), AuthState::LoggedIn);
}

#[tokio::test(start_paused = true)]
async fn deletes_look_up_the_viewer() {
    let h = Harness::logged_in(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.start();
    h.edit(2, |e| e.progress = 1);
    advance(11).await;
    h.delete(2);
    assert!(
        h.store
            .get_entry(AnimeId(2))
            .unwrap()
            .unwrap()
            .pending_delete
    );
    advance(11).await;
    assert_eq!(saves(&h), ["save:2", "delete:2"]);
    assert!(h.api.calls().contains(&"viewer".to_string()));
    assert_eq!(h.store.get_entry(AnimeId(2)).unwrap(), None);
    assert!(h.api.with(|s| s.list.is_empty()));
}

#[tokio::test(start_paused = true)]
async fn edit_during_flight_is_sent_again() {
    let h = Harness::logged_in(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    let gate = Arc::new(Notify::new());
    h.api.with(|s| s.gate = Some(gate.clone()));
    h.start();
    h.edit(1, |e| e.progress = 1);
    advance(11).await;
    assert_eq!(saves(&h), ["save:1"]);
    // Request in flight: the user watches another episode.
    h.edit(1, |e| e.progress = 2);
    h.api.with(|s| s.gate = None);
    gate.notify_one();
    advance(1).await;
    // Server answered with progress 1; the re-edited field stays local and queued.
    assert_eq!(h.store.get_entry(AnimeId(1)).unwrap().unwrap().progress, 2);
    let q = h.store.queue_item(AnimeId(1)).unwrap().unwrap();
    assert_eq!(q.patch.progress, Some(2));
    advance(11).await;
    assert_eq!(saves(&h), ["save:1", "save:1"]);
    assert_eq!(h.api.with(|s| s.list[&AnimeId(1)].progress), 2);
    assert_eq!(h.store.queue_len().unwrap(), 0);
}

#[tokio::test(start_paused = true)]
async fn public_list_without_account() {
    let h = Harness::new(SyncConfig {
        username: "someone".into(),
        ..Default::default()
    });
    h.api.with(|s| {
        s.list.insert(AnimeId(2), {
            let mut e = ListEntry::new(AnimeId(2));
            e.remote_id = Some(EntryId(9));
            e
        });
    });
    h.start();
    advance(1).await;
    assert!(
        h.api
            .calls()
            .contains(&"list:Name(\"someone\")".to_string())
    );
    assert_eq!(h.store.list_entries().unwrap().len(), 1);
    // Edits without an account are queued, never sent.
    h.edit(1, |e| e.progress = 1);
    assert!(
        h.drain_events()
            .contains(&SyncEvent::QueuedWhileUnauthenticated(AnimeId(1)))
    );
    advance(60).await;
    assert!(saves(&h).is_empty());
}

#[tokio::test(start_paused = true)]
async fn login_verifies_and_caches_the_viewer() {
    let h = Harness::new(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    let bad = h.svc.login(token("bad"), QueuedEdits::Ask).await;
    assert!(bad.is_err());
    assert!(!h.api.has_token());
    let expired = h
        .svc
        .login(
            AccessToken {
                token: "good".into(),
                expires_at: Some(T0 - 1),
            },
            QueuedEdits::Ask,
        )
        .await;
    assert!(matches!(expired, Err(seiton_sync::SyncError::TokenExpired)));
    let v = h.svc.login(token("good"), QueuedEdits::Ask).await.unwrap();
    assert_eq!(v.id, VIEWER_ID);
    assert!(h.store.kv_get(seiton_sync::VIEWER_KEY).unwrap().is_some());
    h.svc.logout().unwrap();
    assert_eq!(h.svc.viewer(), None);
    assert_eq!(h.svc.auth_state(), AuthState::LoggedOut);
}

/// A scoring system changed on AniList arrives with the next pull and is cached.
#[tokio::test(start_paused = true)]
async fn a_pull_picks_up_a_changed_score_format() {
    let h = Harness::new(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.start();
    h.svc.login(token("good"), QueuedEdits::Ask).await.unwrap();
    advance(1).await;
    let format = |h: &Harness| h.svc.viewer().map(|v| v.score_format);
    assert_eq!(format(&h), Some(ScoreFormat::Point100));
    h.api.with(|s| s.score_format = ScoreFormat::Point5);
    h.svc.synchronize();
    advance(1).await;
    assert_eq!(format(&h), Some(ScoreFormat::Point5));
    let saved = h.store.kv_get(seiton_sync::VIEWER_KEY).unwrap().unwrap();
    assert!(saved.contains("POINT_5"), "{saved}");
}

/// #243: account A's queued edits are never pushed with account B's token.
#[tokio::test(start_paused = true)]
async fn switching_account_asks_before_dropping_the_previous_queue() {
    let h = Harness::new(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.api.with(|s| {
        s.list.insert(AnimeId(1), on_server(1, 3));
    });
    h.start();
    h.svc.login(token("good"), QueuedEdits::Ask).await.unwrap();
    advance(1).await;
    assert_eq!(h.svc.list_owner().map(|v| v.id), Some(VIEWER_ID));
    assert!(
        h.store
            .get_entry(AnimeId(1))
            .unwrap()
            .unwrap()
            .remote_id
            .is_some()
    );

    // Logged out, the user edits A's list: queued for A.
    h.svc.logout().unwrap();
    h.edit(1, |e| e.progress = 9);
    advance(60).await;

    // Logging in as B refuses and keeps everything as it was.
    let err = h.svc.login(token("other"), QueuedEdits::Ask).await;
    match err {
        Err(SyncError::AccountSwitch {
            previous,
            next,
            queued,
        }) => {
            assert_eq!(
                (previous.as_str(), next.as_str(), queued),
                ("tester", "second", 1)
            );
        }
        other => panic!("expected AccountSwitch, got {other:?}"),
    }
    assert!(!h.api.has_token());
    assert_eq!(h.svc.auth_state(), AuthState::LoggedOut);
    assert_eq!(h.store.queue_len().unwrap(), 1);
    advance(60).await;
    assert!(saves(&h).is_empty());

    // The user chose to discard them: B's list replaces A's, nothing is sent.
    let v = h
        .svc
        .login(token("other"), QueuedEdits::Discard)
        .await
        .unwrap();
    assert_eq!(v.id, OTHER_ID);
    assert_eq!(h.store.queue_len().unwrap(), 0);
    assert_eq!(h.svc.list_owner().map(|v| v.id), Some(OTHER_ID));
    advance(1).await;
    assert!(saves(&h).is_empty());
    assert!(h.api.calls().contains(&format!("list:Id({OTHER_ID})")));
    assert_eq!(h.store.get_entry(AnimeId(1)).unwrap().unwrap().progress, 3);
}

/// #243: the same account logs in again: its queue is sent as usual, no question asked.
#[tokio::test(start_paused = true)]
async fn logging_in_again_as_the_same_account_keeps_the_queue() {
    let h = Harness::new(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.api.with(|s| {
        s.list.insert(AnimeId(1), on_server(1, 3));
    });
    h.start();
    h.svc.login(token("good"), QueuedEdits::Ask).await.unwrap();
    advance(1).await;
    h.svc.logout().unwrap();
    h.edit(1, |e| e.progress = 9);
    h.svc.login(token("good"), QueuedEdits::Ask).await.unwrap();
    advance(15).await;
    assert_eq!(saves(&h), ["save:1"]);
    assert_eq!(h.api.with(|s| s.list[&AnimeId(1)].progress), 9);
    assert_eq!(h.store.queue_len().unwrap(), 0);
}

/// #243: when the list's owner is unknown (a public list was read), its entry ids are not
/// trusted: the new account's list is pulled first and the queued edit goes out with the new
/// account's entry id.
#[tokio::test(start_paused = true)]
async fn an_unknown_owner_pulls_before_pushing() {
    let h = Harness::new(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    // On AniList, the account's entry for anime 1 has id 101 (`on_server`).
    h.api.with(|s| {
        s.list.insert(AnimeId(1), on_server(1, 3));
    });
    h.start();
    // Locally: an entry carrying somebody else's entry id, edited while logged out.
    h.edit(1, |e| {
        e.remote_id = Some(EntryId(99));
        e.progress = 5;
    });
    advance(60).await;
    assert!(h.svc.list_owner().is_none());

    h.svc.login(token("good"), QueuedEdits::Ask).await.unwrap();
    advance(15).await;
    let calls: Vec<String> = h
        .api
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("save") || c.starts_with("list"))
        .collect();
    assert_eq!(calls, [format!("list:Id({VIEWER_ID})").as_str(), "save:1"]);
    // The fake asserts the entry id it is sent; the save landed on the right entry.
    assert_eq!(h.api.with(|s| s.list[&AnimeId(1)].progress), 5);
    assert_eq!(
        h.store.get_entry(AnimeId(1)).unwrap().unwrap().remote_id,
        h.api.with(|s| s.list[&AnimeId(1)].remote_id)
    );
    assert_eq!(h.store.queue_len().unwrap(), 0);
}

/// #243: reading a public list while logged out does not forget whose queue this is, and
/// the entry ids it brought are not trusted when the owner logs in again.
#[tokio::test(start_paused = true)]
async fn a_public_pull_keeps_the_queue_owner() {
    let h = Harness::new(SyncConfig {
        sync_at_startup: false,
        username: "someone".into(),
        ..Default::default()
    });
    h.api.with(|s| {
        s.list.insert(AnimeId(1), on_server(1, 3));
    });
    h.start();
    h.svc.login(token("good"), QueuedEdits::Ask).await.unwrap();
    advance(1).await;

    // Logged out, an edit is queued for A; then the public list is read.
    h.svc.logout().unwrap();
    h.edit(1, |e| e.progress = 9);
    h.svc.synchronize();
    advance(5).await;
    assert!(
        h.api
            .calls()
            .contains(&"list:Name(\"someone\")".to_string())
    );
    assert_eq!(h.svc.list_owner().map(|v| v.id), Some(VIEWER_ID));

    // B is still asked first.
    let err = h.svc.login(token("other"), QueuedEdits::Ask).await;
    assert!(
        matches!(err, Err(SyncError::AccountSwitch { .. })),
        "{err:?}"
    );
    assert_eq!(h.store.queue_len().unwrap(), 1);

    // A logs in again: its queue is kept, but the list is pulled before the push.
    let before = h.api.calls().len();
    h.svc.login(token("good"), QueuedEdits::Ask).await.unwrap();
    advance(15).await;
    let calls: Vec<String> = h.api.calls()[before..]
        .iter()
        .filter(|c| c.starts_with("save") || c.starts_with("list"))
        .cloned()
        .collect();
    assert_eq!(calls, [format!("list:Id({VIEWER_ID})").as_str(), "save:1"]);
    assert_eq!(h.api.with(|s| s.list[&AnimeId(1)].progress), 9);
    assert_eq!(h.store.queue_len().unwrap(), 0);
}

/// #243: a restored session does not trust the entry ids of a public list read before it.
#[tokio::test(start_paused = true)]
async fn a_restored_session_pulls_first_after_a_public_list() {
    let h = Harness::new(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.api.with(|s| {
        s.list.insert(AnimeId(1), on_server(1, 3));
    });
    // Locally: an entry with the public list's entry id, edited before the restart.
    h.edit(1, |e| {
        e.remote_id = Some(EntryId(99));
        e.progress = 5;
    });
    h.store.kv_set(seiton_sync::LIST_PUBLIC_KEY, "1").unwrap();
    h.svc.restore_session(Some(token("good")));
    h.start();
    advance(15).await;
    let calls: Vec<String> = h
        .api
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("save") || c.starts_with("list"))
        .collect();
    assert_eq!(calls, [format!("list:Id({VIEWER_ID})").as_str(), "save:1"]);
    assert_eq!(h.api.with(|s| s.list[&AnimeId(1)].progress), 5);
    assert!(
        h.store
            .kv_get(seiton_sync::LIST_PUBLIC_KEY)
            .unwrap()
            .is_none()
    );
}

/// #243: a refused switch while logged in leaves the running session alone: the token in use
/// stays the first account's and its queue is still sent.
#[tokio::test(start_paused = true)]
async fn a_refused_switch_keeps_the_session() {
    let h = Harness::new(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.api.with(|s| {
        s.list.insert(AnimeId(1), on_server(1, 3));
    });
    h.start();
    h.svc.login(token("good"), QueuedEdits::Ask).await.unwrap();
    advance(1).await;
    // Still settling, so queued, when the second token is pasted.
    h.edit(1, |e| e.progress = 9);
    let err = h.svc.login(token("other"), QueuedEdits::Ask).await;
    assert!(
        matches!(err, Err(SyncError::AccountSwitch { .. })),
        "{err:?}"
    );
    assert_eq!(h.api.with(|s| s.token.clone()).as_deref(), Some("good"));
    assert_eq!(h.svc.auth_state(), AuthState::LoggedIn);
    assert_eq!(h.svc.viewer().map(|v| v.id), Some(VIEWER_ID));
    advance(15).await;
    assert_eq!(saves(&h), ["save:1"]);
    assert_eq!(h.api.with(|s| s.list[&AnimeId(1)].progress), 9);
}

/// #243: the account does not change while an update is on its way. Its answer would put the
/// previous account's entry id back after the switch forgot them.
#[tokio::test(start_paused = true)]
async fn no_switch_while_an_update_is_in_flight() {
    let h = Harness::new(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.api.with(|s| {
        s.list.insert(AnimeId(1), on_server(1, 3));
    });
    h.start();
    h.svc.login(token("good"), QueuedEdits::Ask).await.unwrap();
    advance(1).await;
    let gate = Arc::new(Notify::new());
    h.api.with(|s| s.gate = Some(gate.clone()));
    h.edit(1, |e| e.progress = 9);
    advance(11).await;
    assert!(h.store.queue_in_flight().unwrap());

    let err = h.svc.login(token("other"), QueuedEdits::Discard).await;
    assert!(matches!(err, Err(SyncError::Busy(_))), "{err:?}");
    assert_eq!(h.svc.list_owner().map(|v| v.id), Some(VIEWER_ID));
    assert_eq!(h.api.with(|s| s.token.clone()).as_deref(), Some("good"));

    // The update lands on the first account's list; then the switch goes through.
    h.api.with(|s| s.gate = None);
    gate.notify_one();
    advance(1).await;
    assert_eq!(h.api.with(|s| s.list[&AnimeId(1)].progress), 9);
    h.svc.login(token("other"), QueuedEdits::Ask).await.unwrap();
    assert_eq!(h.svc.list_owner().map(|v| v.id), Some(OTHER_ID));
}

#[tokio::test(start_paused = true)]
async fn search_falls_back_offline() {
    let h = Harness::new(SyncConfig::default());
    let q = SearchParams {
        text: Some("meshi".into()),
        ..Default::default()
    };
    let r = h.svc.search(&q, false).await.unwrap();
    assert_eq!(r.source, SearchSource::Remote);
    assert_eq!(r.anime.len(), 1);

    h.api.with(|s| s.online = false);
    let r = h.svc.search(&q, true).await.unwrap();
    assert!(matches!(r.source, SearchSource::Cached { .. }));
    assert_eq!(r.anime[0].id, AnimeId(2));
    assert_eq!(h.svc.connectivity(), Connectivity::Offline);

    // Never searched: local filter over cached metadata.
    let r = h
        .svc
        .search(
            &SearchParams {
                text: Some("dungeon".into()),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap();
    assert_eq!(r.source, SearchSource::Local);
    assert_eq!(r.anime.len(), 1);
    // SRCH-05: the local-only search works online too.
    h.api.with(|s| s.online = true);
    let r = h
        .svc
        .search_local(&SearchParams {
            text: Some("dungeon".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.source, SearchSource::Local);
    assert_eq!(r.anime.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_fresh_search_is_not_asked_again() {
    let h = Harness::new(SyncConfig::default());
    let q = SearchParams {
        text: Some("meshi".into()),
        ..Default::default()
    };
    h.svc.search(&q, false).await.unwrap();
    // Not noticed to be offline yet: the cached answer needs no request, F5 does.
    h.api.with(|s| s.online = false);
    let r = h.svc.search(&q, false).await.unwrap();
    assert_eq!((r.source, r.anime.len()), (SearchSource::Remote, 1));
    let r = h.svc.search(&q, true).await.unwrap();
    assert!(matches!(r.source, SearchSource::Cached { .. }));
}

#[tokio::test(start_paused = true)]
async fn offline_load_more_uses_cached_pages_only() {
    let h = Harness::new(SyncConfig::default());
    let page = |page| SearchParams {
        text: Some("meshi".into()),
        page,
        ..Default::default()
    };
    h.svc.search(&page(1), false).await.unwrap();
    h.svc.search(&page(2), false).await.unwrap();
    h.api.with(|s| s.online = false);
    let r = h.svc.search(&page(1), true).await.unwrap();
    assert!(matches!(r.source, SearchSource::Cached { .. }));
    assert!(r.has_next_page, "page 2 is cached");
    let r = h.svc.search(&page(2), false).await.unwrap();
    assert!(!r.has_next_page, "page 3 was never fetched");
    // An uncached later page does not repeat the local results.
    let r = h.svc.search(&page(3), false).await.unwrap();
    assert_eq!(r.source, SearchSource::Local);
    assert!(r.anime.is_empty());
}

#[tokio::test(start_paused = true)]
async fn mappings_are_cached_and_misses_remembered() {
    let h = Harness::new(SyncConfig::default());
    let m = h.svc.mapping(AnimeId(1)).await.unwrap().unwrap();
    assert_eq!(m.offset(), 12);
    assert!(h.svc.mapping(AnimeId(1)).await.unwrap().is_some());
    assert_eq!(h.mapping.calls.load(Ordering::SeqCst), 1);
    assert!(h.svc.mapping(AnimeId(404)).await.unwrap().is_none());
    assert!(h.svc.mapping(AnimeId(404)).await.unwrap().is_none());
    assert_eq!(h.mapping.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test(start_paused = true)]
async fn a_refetch_without_stills_keeps_the_cached_ones() {
    // The fake answers without TVDB data, like AniZip at times does for a show it had stills for.
    let h = Harness::new(SyncConfig::default());
    let still = "https://artworks.thetvdb.com/banners/v4/episode/1/screencap/a.jpg";
    let cached = serde_json::json!({
        "episodeCount": 12,
        "mappings": {"thetvdb_id": 7},
        "episodes": {"1": {"episodeNumber": 1, "image": still, "title": {"en": "Start"}}}
    });
    h.store.mapping_put(AnimeId(1), &cached, 0).unwrap();
    let m = h.svc.mapping(AnimeId(1)).await.unwrap().unwrap();
    assert_eq!(
        h.mapping.calls.load(Ordering::SeqCst),
        1,
        "the old copy was stale"
    );
    let e = m.episode(1).unwrap();
    assert_eq!(e.image.as_deref(), Some(still));
    assert_eq!(e.best_title(), Some("Start"));
    // The refetch's own values are kept too, and the merge is what the cache holds now.
    assert_eq!(m.offset(), 12);
    let stored = h.store.mapping_get(AnimeId(1)).unwrap().unwrap().data;
    let stored = seiton_mapping::AnimeMapping::from_json(&stored.to_string()).unwrap();
    assert_eq!(stored, m);
    assert_eq!(stored.mappings.thetvdb_id, Some(7));
}

#[tokio::test(start_paused = true)]
async fn a_refetch_that_is_not_found_keeps_the_cached_mapping() {
    // #376: AniZip answering "not found" for a stale mapping must not wipe its titles and stills.
    let h = Harness::new(SyncConfig::default());
    let cached = serde_json::json!({
        "episodeCount": 12,
        "episodes": {"1": {"episodeNumber": 1, "absoluteEpisodeNumber": 13, "title": {"en": "Start"}}}
    });
    h.store.mapping_put(AnimeId(404), &cached, 0).unwrap();
    let m = h.svc.mapping(AnimeId(404)).await.unwrap().unwrap();
    assert_eq!(
        h.mapping.calls.load(Ordering::SeqCst),
        1,
        "the old copy was stale"
    );
    assert_eq!(m.episode(1).unwrap().best_title(), Some("Start"));
    assert_eq!(m.offset(), 12);
    // The cache still holds the old mapping, with a renewed fetch time: no refetch right away.
    let stored = h.store.mapping_get(AnimeId(404)).unwrap().unwrap();
    assert_eq!(stored.data, cached);
    assert_eq!(stored.fetched_at, T0);
    assert_eq!(h.svc.mapping(AnimeId(404)).await.unwrap(), Some(m));
    assert_eq!(h.mapping.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn airing_mappings_refresh_within_the_week() {
    // #177: a weekly show's mapping must not wait 7 days for the newest episode.
    let h = Harness::new(SyncConfig::default());
    let mut airing = anime(1, "Frieren");
    airing.status = Some(AiringStatus::Releasing);
    h.store.upsert_anime(&airing, T0).unwrap();
    h.store
        .upsert_anime(&anime(2, "Dungeon Meshi"), T0)
        .unwrap();
    for id in [1, 2] {
        h.svc.mapping(AnimeId(id)).await.unwrap();
    }
    assert_eq!(h.mapping.calls.load(Ordering::SeqCst), 2);
    tokio::time::advance(Duration::from_secs(7 * 3600)).await;
    for id in [1, 2] {
        h.svc.mapping(AnimeId(id)).await.unwrap();
    }
    assert_eq!(
        h.mapping.calls.load(Ordering::SeqCst),
        3,
        "only the airing one is refetched"
    );
}

#[tokio::test(start_paused = true)]
async fn airing_all_keeps_full_metadata() {
    // #242: "show all" media are card-sized; cached full rows must keep their details.
    let h = Harness::new(SyncConfig::default());
    let mut full = anime(1, "Frieren");
    full.description = "Synopsis".into();
    h.store.upsert_anime(&full, T0).unwrap();
    h.api.with(|s| {
        s.airing = [1, 2]
            .into_iter()
            .map(|id| AiringEntry {
                id: id.into(),
                media_id: AnimeId(id),
                episode: 1,
                airing_at: T0 + 3600,
                anime: Some(anime(id, "Card")),
            })
            .collect();
    });
    let entries = h.svc.airing_all(T0, T0 + 86_400).await.unwrap();
    assert_eq!(entries.len(), 2);
    let kept = h.store.get_anime(AnimeId(1)).unwrap().unwrap();
    assert_eq!(kept.description, "Synopsis");
    assert_eq!(kept.title_safe(), "Frieren");
    assert_eq!(kept.fetched_at, T0);
    let added = h.store.get_anime(AnimeId(2)).unwrap().unwrap();
    assert_eq!(added.title_safe(), "Card");
}

#[tokio::test(start_paused = true)]
async fn schedule_and_stale_metadata() {
    let h = Harness::logged_in(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.edit(1, |e| e.status = ListStatus::Current);
    h.edit(2, |e| e.status = ListStatus::Dropped);
    h.api.with(|s| {
        s.airing = vec![
            AiringEntry {
                id: 1,
                media_id: AnimeId(1),
                episode: 5,
                airing_at: T0 + 3600,
                anime: None,
            },
            AiringEntry {
                id: 2,
                media_id: AnimeId(2),
                episode: 9,
                airing_at: T0 + 7200,
                anime: None,
            },
        ]
    });
    assert!(h.svc.refresh_schedule(false).await.unwrap());
    let rows = h.store.airing_between(T0, T0 + 86_400).unwrap();
    assert_eq!(rows.len(), 1, "only Watching/Planning entries");
    assert!(!h.svc.refresh_schedule(false).await.unwrap(), "fresh");

    // Metadata stored at T0 is stale after 7 days (finished anime); anime 3 is not listed.
    tokio::time::advance(Duration::from_secs(8 * 86_400)).await;
    let n = h.svc.refresh_stale_metadata().await.unwrap();
    assert_eq!(n, 2);
    // AniList removed anime 2: dropped locally unless queued.
    h.api.with(|s| {
        s.anime.remove(&AnimeId(2));
    });
    let _ = h.svc.refresh_anime(AnimeId(2)).await;
    // Anime 2 still has a queued edit (never pushed: the loop is not running), so it stays.
    assert!(h.store.get_anime(AnimeId(2)).unwrap().is_some());
}

#[tokio::test(start_paused = true)]
async fn server_trouble_holds_every_push() {
    let h = Harness::logged_in(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.api.with(|s| {
        s.fail.push_back(ApiError::Server {
            status: 502,
            message: "Bad gateway".into(),
        })
    });
    h.start();
    h.edit(1, |e| e.progress = 1);
    h.edit(2, |e| e.progress = 1);
    advance(11).await;
    assert_eq!(saves(&h), ["save:1"]);
    assert_eq!(h.svc.connectivity(), Connectivity::Degraded);
    advance(120).await;
    assert_eq!(saves(&h), ["save:1"], "item 2 waits too");
    advance(200).await;
    assert_eq!(saves(&h), ["save:1", "save:1", "save:2"]);
    assert_eq!(h.svc.connectivity(), Connectivity::Online);
    assert_eq!(h.store.queue_len().unwrap(), 0);
}

#[tokio::test(start_paused = true)]
async fn seasons_are_reviewed_and_cached_for_offline() {
    use seiton_core::{FuzzyDate, Season, SeasonName};
    let h = Harness::new(SyncConfig::default());
    let fall = Season::new(SeasonName::Fall, 2023);
    let in_fall = |id: u32, title: &str, start: FuzzyDate| {
        let mut a = anime(id, title);
        a.season = Some(SeasonName::Fall);
        a.season_year = Some(2023);
        a.start_date = start;
        a
    };
    h.api.with(|s| {
        let mut adult = in_fall(12, "Adult", FuzzyDate::new(2023, 10, 1));
        adult.is_adult = true;
        for a in [
            in_fall(10, "In season", FuzzyDate::new(2023, 10, 5)),
            in_fall(11, "Wrong start", FuzzyDate::new(2023, 6, 1)),
            adult,
            in_fall(13, "TBA", FuzzyDate::EMPTY),
        ] {
            s.anime.insert(a.id, a);
        }
    });
    // A cached anime the season query does not return, but which starts in the season.
    let mut local = anime(20, "Local");
    local.start_date = FuzzyDate::new(2023, 9, 20);
    h.store.upsert_anime(&local, T0).unwrap();

    let ids = |v: &[Anime]| {
        let mut ids: Vec<u32> = v.iter().map(|a| a.id.0).collect();
        ids.sort();
        ids
    };
    let r = h.svc.refresh_season(fall, false).await.unwrap();
    assert!(r.remote);
    assert_eq!(ids(&r.anime), [10, 13, 20]);
    assert_eq!(r.fetched_at, Some(T0));

    // Fresh cache: no new request.
    let searches = |h: &Harness| h.api.calls().iter().filter(|c| *c == "search").count();
    let before = searches(&h);
    let r = h.svc.refresh_season(fall, false).await.unwrap();
    assert!(!r.remote);
    assert_eq!(searches(&h), before);

    // Offline, even when forced: the cached season.
    h.api.with(|s| s.online = false);
    let r = h.svc.refresh_season(fall, true).await.unwrap();
    assert!(!r.remote);
    assert_eq!(ids(&r.anime), [10, 13, 20]);
    assert_eq!(h.svc.connectivity(), Connectivity::Offline);
    let r = h.svc.season_cached(fall).unwrap();
    assert_eq!(ids(&r.anime), [10, 13, 20]);

    // Never downloaded: only cached anime in range.
    let winter = Season::new(SeasonName::Winter, 2024);
    let r = h.svc.refresh_season(winter, false).await.unwrap();
    assert!(r.anime.is_empty() && r.fetched_at.is_none());
}

#[tokio::test(start_paused = true)]
async fn adult_anime_follow_the_setting() {
    let h = Harness::new(SyncConfig::default());
    let mut adult = anime(9, "Meshi After Dark");
    adult.is_adult = true;
    h.api.with(|s| s.anime.insert(AnimeId(9), adult.clone()));
    let q = SearchParams {
        text: Some("meshi".into()),
        ..Default::default()
    };
    let r = h.svc.search(&q, false).await.unwrap();
    assert_eq!(
        r.anime.iter().map(|a| a.id.0).collect::<Vec<_>>(),
        [2],
        "hidden by default"
    );
    // The local search follows the setting too, not the request (SRCH-05).
    h.store.upsert_animes(&[adult], 0).unwrap();
    let local = |adult| {
        let params = SearchParams { adult, ..q.clone() };
        h.svc.search_local(&params).unwrap().anime.len()
    };
    assert_eq!(local(None), 1);
    h.svc.set_config(SyncConfig {
        show_adult: true,
        ..Default::default()
    });
    let r = h.svc.search(&q, false).await.unwrap();
    assert_eq!(r.anime.len(), 2);
    assert_eq!(local(Some(false)), 2);
}

#[tokio::test(start_paused = true)]
async fn retry_now_sends_a_failed_item_at_once() {
    let h = Harness::logged_in(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.api.with(|s| {
        s.fail
            .push_back(ApiError::GraphQL("Validation error".into()))
    });
    h.start();
    h.edit(1, |e| e.progress = 1);
    advance(11).await;
    assert_eq!(saves(&h), ["save:1"]);
    assert!(h.svc.retry_now(AnimeId(1)));
    advance(1).await;
    assert_eq!(saves(&h), ["save:1", "save:1"]);
    assert_eq!(h.store.queue_len().unwrap(), 0);
}

/// AniZip answers after a second; counts the requests in flight.
#[derive(Default)]
struct SlowMapping {
    in_flight: AtomicUsize,
    most: AtomicUsize,
    calls: AtomicUsize,
}

impl MappingProvider for SlowMapping {
    fn fetch(&self, anilist_id: u32) -> BoxFuture<'_, Result<FetchedMapping, MappingError>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs(1)).await;
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            FakeMapping::default().fetch(anilist_id).await
        })
    }
}

#[tokio::test(start_paused = true)]
async fn library_scan_fetches_run_side_by_side() {
    let api = FakeApi::default();
    api.with(|s| {
        s.online = true;
        s.anime.insert(AnimeId(1), anime(1, "Frieren"));
        s.anime.insert(AnimeId(2), anime(2, "Dungeon Meshi"));
    });
    let store = Store::open_in_memory().unwrap();
    let mapping = Arc::new(SlowMapping::default());
    let (svc, _events) = SyncService::new(
        store.clone(),
        Arc::new(api.clone()),
        mapping.clone(),
        Arc::new(TokioClock::new(T0)),
        SyncConfig::default(),
    );
    let ids: Vec<AnimeId> = (10..20).map(AnimeId).collect();
    let start = tokio::time::Instant::now();
    svc.fetch_missing(&[AnimeId(1), AnimeId(2), AnimeId(404)], &ids)
        .await;
    // Ten one-second fetches, four at a time: three rounds, not ten.
    assert_eq!(start.elapsed(), Duration::from_secs(3));
    assert_eq!(mapping.calls.load(Ordering::SeqCst), 10);
    assert_eq!(mapping.most.load(Ordering::SeqCst), 4);
    for id in &ids {
        assert!(store.mapping_get(*id).unwrap().is_some(), "{id} cached");
    }
    // The metadata came in alongside; an unknown anime is skipped.
    assert!(store.get_anime(AnimeId(1)).unwrap().is_some());
    assert!(store.get_anime(AnimeId(2)).unwrap().is_some());
    let mut details: Vec<String> = api
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("details:"))
        .collect();
    details.sort();
    assert_eq!(details, ["details:1", "details:2", "details:404"]);
}

#[tokio::test(start_paused = true)]
async fn a_long_list_schedule_is_fetched_in_chunks() {
    let h = Harness::logged_in(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    for id in 1..=150 {
        h.edit(id, |e| e.status = ListStatus::Planning);
    }
    let row = |id: u32| AiringEntry {
        id: id.into(),
        media_id: AnimeId(id),
        episode: 1,
        airing_at: T0 + 3600,
        anime: None,
    };
    h.api.with(|s| s.airing = vec![row(1), row(150)]);
    assert!(h.svc.refresh_schedule(true).await.unwrap());
    let airing = h.api.calls().iter().filter(|c| *c == "airing").count();
    assert_eq!(airing, 2, "100 ids per query");
    let rows = h.store.airing_between(T0, T0 + 86_400).unwrap();
    assert_eq!(rows.len(), 2, "rows of both chunks are kept");

    // One failing chunk fails the refresh and keeps the cached rows.
    h.api.with(|s| s.online = false);
    assert!(h.svc.refresh_schedule(true).await.is_err());
    assert_eq!(h.store.airing_between(T0, T0 + 86_400).unwrap().len(), 2);
}

/// #435: the Schedule keeps its past, also of a show that is finished, and loads older days
/// when they are asked for.
#[tokio::test(start_paused = true)]
async fn the_schedule_keeps_its_past() {
    const DAY: i64 = 86_400;
    let h = Harness::logged_in(SyncConfig {
        sync_at_startup: false,
        ..Default::default()
    });
    h.edit(1, |e| e.status = ListStatus::Current);
    h.edit(2, |e| e.status = ListStatus::Completed);
    h.edit(3, |e| e.status = ListStatus::Dropped);
    let row = |id: u32, episode, airing_at| AiringEntry {
        id: u64::from(id * 100 + episode),
        media_id: AnimeId(id),
        episode,
        airing_at,
        anime: None,
    };
    let old = T0 - 100 * DAY;
    h.api.with(|s| {
        s.airing = vec![
            row(1, 1, old),
            row(2, 1, old),
            row(3, 1, old),
            row(1, 15, T0 - DAY),
            row(2, 15, T0 - DAY),
            row(1, 16, T0 + DAY),
            row(2, 16, T0 + DAY),
        ];
    });
    let cached = || -> Vec<(u32, u32)> {
        let rows = h.store.airing_between(0, i64::MAX).unwrap();
        rows.iter().map(|r| (r.anime_id.0, r.episode)).collect()
    };
    assert!(h.svc.refresh_schedule(true).await.unwrap());
    assert_eq!(cached(), [(1, 15), (2, 15), (1, 16)]);

    let block = seiton_sync::past_block(old);
    let requests = || h.api.calls().iter().filter(|c| *c == "airing").count();
    let before = requests();
    h.svc.load_past_schedule(block).await.unwrap();
    assert_eq!(cached(), [(1, 1), (2, 1), (1, 15), (2, 15), (1, 16)]);
    h.svc.load_past_schedule(block).await.unwrap();
    assert_eq!(requests(), before + 1, "once");
    assert_eq!(h.store.airing_fetched_at().unwrap(), Some(T0));

    // Finished now: it stays where it aired, and a refresh keeps the older days.
    h.edit(1, |e| e.status = ListStatus::Completed);
    assert!(h.svc.refresh_schedule(true).await.unwrap());
    assert_eq!(cached(), [(1, 1), (2, 1), (1, 15), (2, 15)]);

    // Offline an older stretch fails, and is still missing.
    h.api.with(|s| s.online = false);
    assert!(h.svc.load_past_schedule(block - 1).await.is_err());
    let past = h.store.airing_past().unwrap();
    assert!(past.contains_key(&block) && !past.contains_key(&(block - 1)));
}

fn list_reads(h: &Harness) -> usize {
    let calls = h.api.calls();
    calls.iter().filter(|c| c.starts_with("list:")).count()
}

/// #429: progress made elsewhere arrives without a restart, and nothing polls for it.
#[tokio::test(start_paused = true)]
async fn the_list_is_read_again_when_the_user_comes_back() {
    let h = Harness::logged_in(SyncConfig::default());
    h.api.with(|s| {
        s.list.insert(AnimeId(1), on_server(1, 3));
    });
    h.start();
    advance(1).await;
    assert_eq!(list_reads(&h), 1);
    h.svc.window_activated();
    advance(1).await;
    assert_eq!(list_reads(&h), 1, "read a moment ago");

    h.api.with(|s| s.list.insert(AnimeId(1), on_server(1, 7)));
    advance(2 * 3600).await;
    assert_eq!(list_reads(&h), 1, "no timer");
    h.svc.window_activated();
    advance(1).await;
    assert_eq!(list_reads(&h), 2);
    assert_eq!(h.store.get_entry(AnimeId(1)).unwrap().unwrap().progress, 7);
}

#[tokio::test(start_paused = true)]
async fn the_list_is_read_again_after_a_reconnect() {
    let h = Harness::logged_in(SyncConfig::default());
    h.start();
    advance(1).await;
    h.api.with(|s| s.online = false);
    h.edit(1, |e| e.progress = 1);
    advance(11).await;
    assert_eq!(h.svc.connectivity(), Connectivity::Offline);
    let before = list_reads(&h);
    h.api.with(|s| s.online = true);
    advance(60).await;
    assert_eq!(list_reads(&h), before + 1);
    assert_eq!(saves(&h).last().map(String::as_str), Some("save:1"));
}

#[tokio::test(start_paused = true)]
async fn without_automatic_sync_the_list_is_only_read_on_request() {
    let h = Harness::logged_in(SyncConfig {
        sync_enabled: false,
        ..Default::default()
    });
    h.start();
    advance(2 * 3600).await;
    h.svc.window_activated();
    advance(1).await;
    assert_eq!(list_reads(&h), 0);
}

/// #429: an expired login is not a logged-out one; the public list must not replace its list.
#[tokio::test(start_paused = true)]
async fn an_expired_login_does_not_read_the_public_list() {
    let h = Harness::new(SyncConfig {
        username: "someone".into(),
        ..Default::default()
    });
    h.edit(1, |e| e.progress = 4);
    h.svc.restore_session(Some(AccessToken {
        token: "good".into(),
        expires_at: Some(T0 - 1),
    }));
    h.start();
    advance(1).await;
    h.svc.synchronize();
    advance(1).await;
    assert_eq!(list_reads(&h), 0);
    assert_eq!(h.store.get_entry(AnimeId(1)).unwrap().unwrap().progress, 4);
}
