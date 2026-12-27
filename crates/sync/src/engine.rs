//! The sync service: account, background loop, queue drain and list pull (SYNC-02/03/04/09,
//! DATA-09).

use crate::api::AniListApi;
use crate::clock::Clock;
use crate::connectivity::{Connectivity, ConnectivityTracker, NetworkHint};
use crate::events::{Activity, AuthState, Result, SyncError, SyncEvent};
use seiton_anilist::{AccessToken, Error as ApiError, UserRef, Viewer};
use seiton_core::AnimeId;
use seiton_mapping::MappingProvider;
use seiton_store::{CacheTtls, QueueAction, RETRY_SECS, Store};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::Notify;

/// Store key of the cached viewer (so the account is known offline).
pub const VIEWER_KEY: &str = "anilist.viewer";

/// Store key of the AniList account whose list (and entry ids, and queued edits) the store
/// holds (#243). Unlike [`VIEWER_KEY`] it survives logout: logging in as someone else must
/// not push this account's queue with the new token.
pub const LIST_OWNER_KEY: &str = "anilist.list_owner";

/// Store key set once a public list was read (#243): the entry ids in the store are then that
/// list's, not the owner's, whoever logs in next. The owner stays known, so the edits queued
/// for it are still not pushed for another account.
pub const LIST_PUBLIC_KEY: &str = "anilist.list_public";

/// What [`SyncService::login`] does with edits queued for another account (#243).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueuedEdits {
    /// Refuse with [`SyncError::AccountSwitch`] so the user can choose.
    Ask,
    /// Drop them (the user confirmed); the new account's list replaces the local one.
    Discard,
}

/// Engine options (from `Settings`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncConfig {
    /// SET-ACC-02: push queued edits automatically.
    pub sync_enabled: bool,
    /// Pull the list when the engine starts.
    pub sync_at_startup: bool,
    /// Public list to read when no account is connected.
    pub username: String,
    pub ttls: CacheTtls,
    /// Most anime refreshed per stale-metadata pass.
    pub metadata_batch: usize,
    /// SYNC-12: include adult anime in search and the all-airing schedule.
    pub show_adult: bool,
}

impl Default for SyncConfig {
    fn default() -> Self {
        SyncConfig {
            sync_enabled: true,
            sync_at_startup: true,
            username: String::new(),
            ttls: CacheTtls::default(),
            metadata_batch: 25,
            show_adult: false,
        }
    }
}

/// A list read longer ago than this is read again when the user comes back to the window.
const REREAD_SECS: i64 = 3600;

pub(crate) struct State {
    pub config: SyncConfig,
    pub conn: ConnectivityTracker,
    pub auth: AuthState,
    pub viewer: Option<Viewer>,
    /// A list pull is wanted at or after this time.
    pub pull_at: Option<i64>,
    /// When the list was last read, or the engine started.
    pub list_read_at: i64,
    /// Refresh stale metadata on the next online tick (after a reconnect).
    pub refresh_stale: bool,
    /// Rate limit or server trouble: no queue pushes before this time.
    pub hold_until: Option<i64>,
    /// A login is verifying a token: nothing is pushed or pulled until it knows whose token
    /// it is.
    pub login_pending: bool,
    /// Counts account changes (#243). A list pull that started before a change must not
    /// write the previous account's list and entry ids over the new account's.
    pub account_epoch: u64,
    /// #243: the account changed. Pull the new account's list (and its entry ids) before
    /// pushing anything.
    pub pull_first: bool,
    pub shutdown: bool,
}

pub(crate) struct Inner {
    pub store: Store,
    pub api: Arc<dyn AniListApi>,
    pub mapping: Arc<dyn MappingProvider>,
    pub clock: Arc<dyn Clock>,
    pub events: async_channel::Sender<SyncEvent>,
    pub wake: Notify,
    pub state: Mutex<State>,
}

/// Offline-first sync engine. Cheap to clone; clones share everything.
///
/// Spawn [`run`](Self::run) once on the tokio runtime; call the other methods from anywhere.
/// All network work refreshes the store; the UI renders from the store and listens to the
/// [`SyncEvent`] stream.
#[derive(Clone)]
pub struct SyncService {
    pub(crate) inner: Arc<Inner>,
}

/// How a failed request should be handled.
enum Failure {
    Offline,
    RateLimited(i64),
    Unauthorized(String),
    /// Server trouble: back off, the next item would fail too.
    Degraded,
    /// The reply was not readable AniList JSON, or the client is misconfigured (a captive
    /// portal's login page, a bad proxy): nothing says AniList refused the change (#55).
    Unreadable,
    /// This request is bad (validation, not found...): other items can proceed.
    Permanent,
}

fn classify(e: &ApiError) -> Failure {
    match e {
        ApiError::Offline(_) => Failure::Offline,
        ApiError::RateLimited { retry_after } => {
            Failure::RateLimited(retry_after.map_or(60, |d| d.as_secs().max(1) as i64))
        }
        ApiError::Unauthorized(m) => Failure::Unauthorized(m.clone()),
        ApiError::Server { .. } | ApiError::CloudflareBlock { .. } => Failure::Degraded,
        ApiError::Parse(_) | ApiError::Config(_) => Failure::Unreadable,
        _ => Failure::Permanent,
    }
}

/// What happens to a queue item whose push failed.
enum Requeue {
    /// Not the item's fault (offline, rate limit): try again at this time without recording
    /// a failure, so the page shows it as waiting to sync, not as an error.
    Postpone(i64),
    /// Record the error and try again at this time.
    Retry(i64),
    /// Rejected for good (#55): record the error, never retry automatically.
    Stuck,
}

impl SyncService {
    /// Create the service and the event stream the UI consumes.
    pub fn new(
        store: Store,
        api: Arc<dyn AniListApi>,
        mapping: Arc<dyn MappingProvider>,
        clock: Arc<dyn Clock>,
        config: SyncConfig,
    ) -> (Self, async_channel::Receiver<SyncEvent>) {
        let (tx, rx) = async_channel::unbounded();
        let viewer = store
            .kv_get(VIEWER_KEY)
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str::<Viewer>(&s).ok());
        let svc = SyncService {
            inner: Arc::new(Inner {
                store,
                api,
                mapping,
                clock,
                events: tx,
                wake: Notify::new(),
                state: Mutex::new(State {
                    config,
                    conn: ConnectivityTracker::default(),
                    auth: AuthState::LoggedOut,
                    viewer,
                    pull_at: None,
                    list_read_at: 0,
                    refresh_stale: false,
                    hold_until: None,
                    login_pending: false,
                    account_epoch: 0,
                    pull_first: false,
                    shutdown: false,
                }),
            }),
        };
        (svc, rx)
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn now(&self) -> i64 {
        self.inner.clock.now()
    }

    pub(crate) fn emit(&self, e: SyncEvent) {
        let _ = self.inner.events.try_send(e);
    }

    pub fn store(&self) -> &Store {
        &self.inner.store
    }

    fn wake(&self) {
        self.inner.wake.notify_one();
    }

    // ---- account --------------------------------------------------------------------------

    /// Startup: install the stored token (from the keyring) without touching the network.
    pub fn restore_session(&self, token: Option<AccessToken>) {
        let now = self.now();
        let auth = match token {
            None => AuthState::LoggedOut,
            Some(t) if t.is_expired(now) => AuthState::Expired(SyncError::TokenExpired.to_string()),
            Some(t) => {
                self.inner.api.set_token(Some(t.token));
                // #243: a public list was read while this session could not be used (a 401
                // marked it expired). Its entry ids are not this account's: forget them and
                // pull before pushing, as a login would.
                let store = &self.inner.store;
                if store.kv_get(LIST_PUBLIC_KEY).ok().flatten().is_some()
                    && store.clear_remote_ids().is_ok()
                    && store.kv_delete(LIST_PUBLIC_KEY).is_ok()
                {
                    let mut s = self.state();
                    s.pull_first = true;
                    s.pull_at = Some(now);
                    s.account_epoch += 1;
                }
                AuthState::LoggedIn
            }
        };
        self.set_auth(auth);
    }

    /// Log in with a token (loopback redirect or pasted): verifies it with a `Viewer` query and
    /// caches the viewer. Requires connectivity.
    ///
    /// #243: when the local list belongs to another account, its entry ids are forgotten and
    /// the new account's list is pulled before anything is pushed. If edits made for that
    /// other account are still queued, `queued` decides: [`QueuedEdits::Ask`] refuses with
    /// [`SyncError::AccountSwitch`], [`QueuedEdits::Discard`] drops them.
    ///
    /// The token only becomes the one in use once the login has succeeded. Until then nothing
    /// changes: a refused or failed login leaves a running session as it was, and no request
    /// made for the previous account can go out with the new token.
    pub async fn login(&self, token: AccessToken, queued: QueuedEdits) -> Result<Viewer> {
        if token.is_expired(self.now()) {
            return Err(SyncError::TokenExpired);
        }
        {
            let mut s = self.state();
            if s.login_pending {
                return Err(SyncError::Busy("Another login is already in progress."));
            }
            // No new pushes or pulls while the account may be changing.
            s.login_pending = true;
        }
        let result = match self.inner.api.viewer_as(token.token.clone()).await {
            Ok(v) => {
                self.note_success();
                self.adopt_account(&v, queued)
                    .and_then(|()| self.save_viewer(&v))
                    .map(|()| {
                        self.inner.api.set_token(Some(token.token));
                        v
                    })
            }
            Err(e) => {
                if e.is_offline() {
                    self.note_offline();
                }
                Err(e.into())
            }
        };
        self.state().login_pending = false;
        match result {
            Ok(v) => {
                self.set_auth(AuthState::LoggedIn);
                self.synchronize();
                Ok(v)
            }
            Err(e) => {
                // Pushes and pulls held back by the login go on.
                self.wake();
                Err(e)
            }
        }
    }

    /// The account whose list the store holds; for stores from before #243, the cached viewer.
    pub fn list_owner(&self) -> Option<Viewer> {
        let store = &self.inner.store;
        [LIST_OWNER_KEY, VIEWER_KEY].into_iter().find_map(|key| {
            store
                .kv_get(key)
                .ok()
                .flatten()
                .and_then(|s| serde_json::from_str::<Viewer>(&s).ok())
        })
    }

    fn set_list_owner(&self, v: &Viewer) -> Result<()> {
        let json = serde_json::to_string(v).unwrap_or_default();
        self.inner.store.kv_set(LIST_OWNER_KEY, &json)?;
        Ok(())
    }

    /// #243: make `v` the owner of the local list. Same account: nothing to do, unless a
    /// public list was read since, which brought entry ids that are not this account's.
    /// Another (or an unknown) account: its queued edits are refused or dropped. Then the
    /// entry ids in the store are forgotten, and the next tick pulls before it pushes.
    fn adopt_account(&self, v: &Viewer, queued: QueuedEdits) -> Result<()> {
        let store = &self.inner.store;
        let owner = self.list_owner();
        let same = owner.as_ref().is_some_and(|o| o.id == v.id);
        let public = store.kv_get(LIST_PUBLIC_KEY)?.is_some();
        if same && !public {
            // Same account: refresh the stored name. A list still downloading was asked for
            // while logged out (a public list): its result is dropped, like after a switch.
            self.state().account_epoch += 1;
            return self.set_list_owner(v);
        }
        // The login holds back new pushes, but one may still be on its way. Its answer would
        // write the entry id it used back into the store, after the ids are forgotten below.
        if store.queue_in_flight()? {
            return Err(SyncError::Busy(
                "A sync update is in progress. Try again in a moment.",
            ));
        }
        if let Some(previous) = owner.filter(|_| !same) {
            let len = store.queue_len()?;
            if len > 0 {
                match queued {
                    QueuedEdits::Ask => {
                        return Err(SyncError::AccountSwitch {
                            previous: previous.name,
                            next: v.name.clone(),
                            queued: len,
                        });
                    }
                    QueuedEdits::Discard => {
                        store.queue_clear()?;
                        self.emit_queue_len();
                    }
                }
            }
        }
        // An unknown owner (a logged-out upgrade, a list never synced) keeps its queue: those
        // edits were not made for another account we know of. The same account keeps its
        // queue too. Without entry ids they go by media id, so they can only ever change this
        // account's list.
        {
            // Under the state lock, so a list pull that is finishing either writes before the
            // ids are forgotten or sees the new epoch and drops its result.
            let mut s = self.state();
            store.clear_remote_ids()?;
            s.pull_first = true;
            s.account_epoch += 1;
        }
        store.kv_delete(LIST_PUBLIC_KEY)?;
        self.set_list_owner(v)
    }

    /// Forget the token and the cached viewer. Queued edits stay queued (for this account:
    /// logging in as someone else asks first, #243).
    pub fn logout(&self) -> Result<()> {
        // Stores from before #243 only know the owner through the cached viewer: keep it.
        if let Some(owner) = self.list_owner() {
            self.set_list_owner(&owner)?;
        }
        self.inner.api.set_token(None);
        self.inner.store.kv_delete(VIEWER_KEY)?;
        self.state().viewer = None;
        self.set_auth(AuthState::LoggedOut);
        Ok(())
    }

    pub fn auth_state(&self) -> AuthState {
        self.state().auth.clone()
    }

    pub fn viewer(&self) -> Option<Viewer> {
        self.state().viewer.clone()
    }

    fn set_auth(&self, auth: AuthState) {
        let changed = {
            let mut s = self.state();
            let changed = s.auth != auth;
            s.auth = auth.clone();
            changed
        };
        if changed {
            self.emit(SyncEvent::Auth(auth));
        }
        self.wake();
    }

    fn save_viewer(&self, v: &Viewer) -> Result<()> {
        let json = serde_json::to_string(v).unwrap_or_default();
        self.inner.store.kv_set(VIEWER_KEY, &json)?;
        self.state().viewer = Some(v.clone());
        Ok(())
    }

    /// The viewer, fetched once if unknown.
    async fn ensure_viewer(&self) -> std::result::Result<Viewer, ApiError> {
        if let Some(v) = self.viewer() {
            return Ok(v);
        }
        let v = self.inner.api.viewer().await?;
        let _ = self.save_viewer(&v);
        Ok(v)
    }

    /// The viewer as AniList has it now. Each pull asks, so a scoring system (or name, avatar)
    /// changed on AniList reaches the app without logging in again.
    async fn refresh_viewer(&self) -> std::result::Result<Viewer, ApiError> {
        let Some(cached) = self.viewer() else {
            return self.ensure_viewer().await;
        };
        let fresh = match self.inner.api.viewer().await {
            Ok(v) => v,
            // Not worth losing the list pull over: the cached viewer still names the account.
            Err(e) if matches!(classify(&e), Failure::Unreadable | Failure::Permanent) => {
                return Ok(cached);
            }
            Err(e) => return Err(e),
        };
        let mut s = self.state();
        // Logged out or switched account meanwhile: the answer is not this account's.
        if s.viewer.as_ref().is_some_and(|v| v.id == fresh.id) {
            let json = serde_json::to_string(&fresh).unwrap_or_default();
            let _ = self.inner.store.kv_set(VIEWER_KEY, &json);
            s.viewer = Some(fresh.clone());
        }
        Ok(fresh)
    }

    // ---- commands -------------------------------------------------------------------------

    /// "Synchronize" (Ctrl+S): push queued edits, then pull the list. Probes at once when
    /// offline.
    pub fn synchronize(&self) {
        let now = self.now();
        {
            let mut s = self.state();
            s.pull_at = Some(now);
            s.conn.probe_now(now);
        }
        self.wake();
    }

    /// The user came back to the window: read the list again when that was long ago, so an edit
    /// here does not undo what was watched elsewhere (#429).
    pub fn window_activated(&self) {
        let now = self.now();
        if now - self.state().list_read_at > REREAD_SECS {
            self.read_again();
        }
    }

    /// Read the list again when it follows AniList by itself.
    fn read_again(&self) {
        let now = self.now();
        let mut s = self.state();
        if s.config.sync_enabled {
            s.pull_at = Some(s.pull_at.map_or(now, |at| at.min(now)));
            drop(s);
            self.wake();
        }
    }

    /// Tell the engine a local edit was queued (`Store::apply_edit`); it re-plans its wake-up.
    pub fn queue_changed(&self, anime_id: AnimeId) {
        if !self.inner.api.has_token() {
            self.emit(SyncEvent::QueuedWhileUnauthenticated(anime_id));
        }
        self.emit_queue_len();
        self.wake();
    }

    /// SYNC-11: send the anime's queued update now (click on a failure notification).
    pub fn retry_now(&self, anime_id: AnimeId) -> bool {
        let now = self.now();
        let found = self
            .inner
            .store
            .queue_retry_now(anime_id, now)
            .unwrap_or(false);
        {
            let mut s = self.state();
            s.hold_until = None;
            s.conn.probe_now(now);
        }
        self.wake();
        found
    }

    /// DATA-09: the OS reports the network went up or down (`seiton_platform::network`). Only
    /// a hint: it schedules a probe now, and the probe's answer decides the state.
    pub fn network_hint(&self, hint: NetworkHint) {
        let now = self.now();
        let due = self.state().conn.on_network_hint(hint, now);
        if due {
            self.wake();
        }
    }

    pub fn set_config(&self, config: SyncConfig) {
        self.state().config = config;
        self.wake();
    }

    pub fn config(&self) -> SyncConfig {
        self.state().config.clone()
    }

    pub fn connectivity(&self) -> Connectivity {
        self.state().conn.state()
    }

    /// Stop [`run`](Self::run) after the current step.
    pub fn shutdown(&self) {
        self.state().shutdown = true;
        self.wake();
    }

    pub(crate) fn emit_queue_len(&self) {
        if let Ok(len) = self.inner.store.queue_len() {
            self.emit(SyncEvent::QueueChanged { len });
        }
    }

    // ---- connectivity bookkeeping ----------------------------------------------------------

    pub(crate) fn note_success(&self) {
        let recovered = self.state().conn.on_success();
        if recovered {
            self.state().refresh_stale = true;
            self.read_again();
            self.emit(SyncEvent::Connectivity(Connectivity::Online));
        }
    }

    /// A probe answered: recovery while offline, otherwise just the end of a hint check.
    fn note_probe_ok(&self) {
        let recovered = self.state().conn.on_probe_ok();
        if recovered {
            self.state().refresh_stale = true;
            self.read_again();
            self.emit(SyncEvent::Connectivity(Connectivity::Online));
        }
    }

    pub(crate) fn note_offline(&self) {
        let now = self.now();
        let was = {
            let mut s = self.state();
            let was = s.conn.state();
            s.conn.on_offline(now);
            was
        };
        if was != Connectivity::Offline {
            self.emit(SyncEvent::Connectivity(Connectivity::Offline));
        }
    }

    pub(crate) fn note_degraded(&self) {
        let was = {
            let mut s = self.state();
            let was = s.conn.state();
            s.conn.on_degraded();
            was
        };
        if was == Connectivity::Online {
            self.emit(SyncEvent::Connectivity(Connectivity::Degraded));
        }
    }

    pub(crate) fn is_online(&self) -> bool {
        self.state().conn.is_online()
    }

    /// Bookkeeping for a failed AniList call made outside the queue.
    pub(crate) fn note_error(&self, e: &ApiError) {
        match classify(e) {
            Failure::Offline => self.note_offline(),
            Failure::Unauthorized(m) => self.set_auth(AuthState::Expired(m)),
            Failure::Degraded => self.note_degraded(),
            Failure::RateLimited(_) | Failure::Unreadable | Failure::Permanent => {}
        }
    }

    fn can_push(&self) -> bool {
        let now = self.now();
        let s = self.state();
        s.hold_until.is_none_or(|h| h <= now)
            && !s.login_pending
            && !s.pull_first
            && s.config.sync_enabled
            && s.auth == AuthState::LoggedIn
            && s.conn.is_online()
            && self.inner.api.has_token()
    }

    // ---- loop ---------------------------------------------------------------------------------

    /// The background loop. Idle costs nothing: it sleeps until the next queue item is due, the
    /// next offline probe, a pull request, or a wake-up from a command.
    pub async fn run(&self) {
        {
            let now = self.now();
            let mut s = self.state();
            let has_account = self.inner.api.has_token() || !s.config.username.is_empty();
            s.list_read_at = now;
            if s.config.sync_at_startup && s.config.sync_enabled && has_account {
                s.pull_at = Some(now);
            }
        }
        self.emit_queue_len();
        loop {
            if self.state().shutdown {
                break;
            }
            self.tick().await;
            if self.state().shutdown {
                break;
            }
            let sleep = self.next_wake().map(|at| {
                let secs = (at - self.now()).max(0) as u64;
                // Re-check at least hourly so long sleeps survive clock jumps (suspend).
                Duration::from_secs(secs.min(3600))
            });
            match sleep {
                Some(d) => {
                    tokio::select! {
                        _ = self.inner.wake.notified() => {}
                        _ = tokio::time::sleep(d) => {}
                    }
                }
                None => self.inner.wake.notified().await,
            }
        }
    }

    /// Everything that is due right now.
    pub(crate) async fn tick(&self) {
        let now = self.now();
        let probe_due = self
            .state()
            .conn
            .next_probe_at()
            .is_some_and(|at| at <= now);
        if probe_due {
            if self.inner.api.probe().await {
                self.note_probe_ok();
            } else {
                self.note_offline();
            }
        }
        if !self.is_online() {
            return;
        }
        if self.can_push() {
            self.drain_queue().await;
        }
        let pull_due = self.state().pull_at.is_some_and(|at| at <= self.now());
        if pull_due && self.is_online() {
            self.pull_list().await;
        }
        let refresh = std::mem::take(&mut self.state().refresh_stale);
        if refresh
            && self.is_online()
            && let Err(e) = self.refresh_stale_metadata().await
        {
            tracing::debug!("stale refresh: {e}");
        }
    }

    /// Unix time of the next thing to do, `None` = wait for a command.
    pub(crate) fn next_wake(&self) -> Option<i64> {
        let now = self.now();
        let (probe, pull, hold) = {
            let s = self.state();
            (
                s.conn.next_probe_at(),
                // A login in progress holds the pull and wakes the loop when it is done.
                s.pull_at.filter(|_| !s.login_pending),
                s.hold_until.filter(|&h| h > now),
            )
        };
        if probe.is_some() {
            return probe;
        }
        [self.queue_due(), pull, hold].into_iter().flatten().min()
    }

    /// When the next queued item may be sent (`None` when nothing can be pushed).
    fn queue_due(&self) -> Option<i64> {
        if !self.can_push() {
            return None;
        }
        self.inner.store.queue_list().ok().and_then(|items| {
            items
                .iter()
                .filter(|i| !i.in_flight && !i.failed_permanently)
                .map(|i| i.next_attempt_at)
                .min()
        })
    }

    // ---- queue ----------------------------------------------------------------------------

    /// Send due queue items, oldest first (SYNC-03). Stops at the first failure that would hit
    /// every item (offline, rate limit, server trouble, expired token).
    pub(crate) async fn drain_queue(&self) {
        let store = &self.inner.store;
        loop {
            if !self.can_push() {
                break;
            }
            let now = self.now();
            let item = match store.queue_next_due(now) {
                Ok(Some(i)) => i,
                Ok(None) => break,
                Err(e) => {
                    self.emit(SyncEvent::Error(e.to_string()));
                    break;
                }
            };
            let item = match store.queue_mark_in_flight(item.id) {
                Ok(i) => i,
                Err(e) => {
                    self.emit(SyncEvent::Error(e.to_string()));
                    break;
                }
            };
            // The item is now in flight: queued rows show "Sending...".
            self.emit_queue_len();
            let remaining = store.queue_len_unsent().unwrap_or(1);
            self.emit(SyncEvent::Activity(Activity::Pushing { remaining }));

            let remote_id = store
                .get_entry(item.anime_id)
                .ok()
                .flatten()
                .and_then(|e| e.remote_id);
            let result = match item.action {
                QueueAction::Delete => match self.ensure_viewer().await {
                    Ok(v) => self
                        .inner
                        .api
                        .delete_entry(v.id, item.anime_id, remote_id)
                        .await
                        .map(|()| None),
                    Err(e) => Err(e),
                },
                QueueAction::Add | QueueAction::Update => self
                    .inner
                    .api
                    .save_entry(item.anime_id, remote_id, item.patch.clone())
                    .await
                    .map(Some),
            };

            match result {
                Ok(server) => {
                    self.note_success();
                    match store.queue_complete_with_entry(item.id, &item.patch, server.as_ref()) {
                        Ok(_) => self.emit(SyncEvent::EntryChanged(item.anime_id)),
                        Err(e) => self.emit(SyncEvent::Error(e.to_string())),
                    }
                    self.emit_queue_len();
                }
                Err(e) => {
                    let msg = e.to_string();
                    let now = self.now();
                    let (requeue, stop) = match classify(&e) {
                        Failure::Offline => {
                            self.note_offline();
                            // Due again as soon as we are back.
                            (Requeue::Postpone(now), true)
                        }
                        Failure::RateLimited(wait) => {
                            // The limit is per client: hold every push, not just this item.
                            self.state().hold_until = Some(now + wait);
                            (Requeue::Postpone(now + wait), true)
                        }
                        Failure::Unauthorized(m) => {
                            self.set_auth(AuthState::Expired(m));
                            (Requeue::Retry(now + RETRY_SECS), true)
                        }
                        Failure::Degraded => {
                            self.note_degraded();
                            self.state().hold_until = Some(now + RETRY_SECS);
                            self.emit(SyncEvent::UpdateFailed {
                                anime_id: item.anime_id,
                                error: msg.clone(),
                            });
                            (Requeue::Retry(now + RETRY_SECS), true)
                        }
                        Failure::Unreadable => {
                            // Not AniList's verdict, and the next item would fail the same way:
                            // keep the edit, retry later and hold the pull (#55).
                            self.state().hold_until = Some(now + RETRY_SECS);
                            self.emit(SyncEvent::UpdateFailed {
                                anime_id: item.anime_id,
                                error: msg.clone(),
                            });
                            (Requeue::Retry(now + RETRY_SECS), true)
                        }
                        Failure::Permanent => {
                            // #55: AniList will keep refusing it. Stop retrying; the next
                            // pull replaces the entry with AniList's version.
                            self.emit(SyncEvent::UpdateFailed {
                                anime_id: item.anime_id,
                                error: msg.clone(),
                            });
                            (Requeue::Stuck, false)
                        }
                    };
                    let saved = match requeue {
                        Requeue::Postpone(at) => store.queue_postpone(item.id, at),
                        Requeue::Retry(at) => store.queue_fail(item.id, &msg, at),
                        Requeue::Stuck => store.queue_fail_permanently(item.id, &msg),
                    };
                    if let Err(e) = saved {
                        self.emit(SyncEvent::Error(e.to_string()));
                    }
                    // The row's error and retry time are stored: let the queue views re-read.
                    self.emit_queue_len();
                    if stop {
                        break;
                    }
                }
            }
        }
        self.emit(SyncEvent::Activity(Activity::Idle));
    }

    // ---- list pull ------------------------------------------------------------------------

    /// Download the list and replace the local one (SYNC-04). With an account, the pull waits
    /// until every queued edit has been pushed (push before pull); without one, the public list
    /// of the configured username is read and queued entries keep their local values. Edits
    /// AniList rejected for good do not hold the pull back: AniList's version replaces them
    /// (#55).
    pub(crate) async fn pull_list(&self) {
        let store = &self.inner.store;
        let epoch = {
            let s = self.state();
            if s.login_pending {
                // A login is deciding whose list this is; it asks for a pull when it is done.
                return;
            }
            s.account_epoch
        };
        let auth = self.auth_state();
        let logged_in = auth == AuthState::LoggedIn && self.inner.api.has_token();
        let username = self.state().config.username.clone();

        let pull_first = self.state().pull_first;
        let user = if logged_in {
            // #243: after an account switch the pull comes first, so the queued edits go out
            // with the new account's entry ids.
            if !pull_first && store.queue_len_unsent().unwrap_or(0) > 0 {
                // Items not yet due (settling, retry wait) or failing: pull once they are sent.
                // (Never reuse the current `pull_at`: it is due, and the loop would spin.)
                let now = self.now();
                let next = self.queue_due().filter(|&t| t > now);
                self.state().pull_at = Some(next.unwrap_or(now + RETRY_SECS));
                return;
            }
            match self.refresh_viewer().await {
                Ok(v) => UserRef::Id(v.id),
                Err(e) => return self.pull_failed(&e, epoch),
            }
        } else if auth == AuthState::LoggedOut && !username.is_empty() {
            // Never with an expired login: the list is still that account's.
            UserRef::Name(username)
        } else {
            self.state().pull_at = None;
            return;
        };

        self.emit(SyncEvent::Activity(Activity::Synchronizing));
        let result = self.inner.api.fetch_list(user).await;
        let items = match result {
            Ok(items) => items,
            Err(e) => return self.pull_failed(&e, epoch),
        };
        self.note_success();
        let now = self.now();
        let animes: Vec<_> = items.iter().map(|i| i.anime.clone()).collect();
        let entries: Vec<_> = items.into_iter().map(|i| i.entry).collect();
        let res = {
            // Checked and written under the state lock (see `adopt_account`).
            let mut s = self.state();
            if s.account_epoch != epoch {
                // #243: the account changed while this list was downloading. It is the
                // previous account's: drop it. The login has asked for a pull of its own.
                drop(s);
                self.emit(SyncEvent::Activity(Activity::Idle));
                return;
            }
            let res = store
                .upsert_animes(&animes, now)
                .and_then(|()| store.replace_list_from_server(&entries));
            s.pull_at = None;
            s.list_read_at = now;
            if logged_in && res.is_ok() {
                s.pull_first = false;
            }
            res
        };
        if !logged_in && res.is_ok() {
            // A public list: the entry ids in the store are no longer the owner's. The owner
            // itself stays, so its queued edits still are not pushed for someone else.
            let _ = store.kv_set(LIST_PUBLIC_KEY, "1");
        }
        match res {
            Ok(stats) => {
                self.emit(SyncEvent::ListReplaced(stats));
                if stats.reverted > 0 {
                    self.emit_queue_len();
                }
            }
            Err(e) => self.emit(SyncEvent::Error(e.to_string())),
        }
        self.emit(SyncEvent::Activity(Activity::Idle));
    }

    fn pull_failed(&self, e: &ApiError, epoch: u64) {
        self.note_error(e);
        let now = self.now();
        let retry = match classify(e) {
            // Retried by the probe loop once we are back online.
            Failure::Offline => Some(now),
            Failure::RateLimited(wait) => Some(now + wait),
            Failure::Degraded => Some(now + RETRY_SECS),
            Failure::Unauthorized(_) | Failure::Unreadable | Failure::Permanent => {
                self.emit(SyncEvent::Error(e.to_string()));
                None
            }
        };
        let mut s = self.state();
        if s.account_epoch != epoch {
            // The account changed meanwhile: its login scheduled a pull, leave that alone.
            drop(s);
            self.emit(SyncEvent::Activity(Activity::Idle));
            return;
        }
        s.pull_at = retry;
        if retry.is_none() {
            s.list_read_at = now;
            // #243: do not hold the queue forever. The old entry ids are gone, so pushes go
            // by media id and cannot touch another account's list.
            s.pull_first = false;
        }
        drop(s);
        self.emit(SyncEvent::Activity(Activity::Idle));
    }
}
