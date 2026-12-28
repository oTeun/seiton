//! seiton-sync: the offline-first sync engine (SYNC-02/03/04/06/09/10, DATA-04/09/10/11,
//! SRCH-06, MATCH-23 caching).
//!
//! SQLite (`seiton-store`) is the source of truth. The UI edits through `Store::apply_edit`
//! and calls [`SyncService::queue_changed`]; [`SyncService::run`] pushes the queue in the
//! background (10 s settle, oldest first, 5 min retry, push before pull) and pulls the list on
//! startup and on request. Connectivity is tracked from request outcomes; while offline a cheap
//! probe backs off from 15 s to 5 min and, on recovery, the queue drains and stale metadata
//! refreshes. The OS network-change hint ([`SyncService::network_hint`]) probes at once when
//! the network comes back or goes away; the probe, not the hint, decides the state. Caches
//! (search, schedule, mappings, images) are stale-while-revalidate and never evicted while
//! offline.
//!
//! Network access goes through object-safe traits ([`AniListApi`], `MappingProvider`,
//! [`ImageTransport`]) and time through [`Clock`], so the whole engine runs in tests against
//! scripted fakes with tokio's paused clock.
//!
//! Idle cost: the loop sleeps until the next queue item is due, the next offline probe, or a
//! command; there is no polling timer.

mod api;
mod caches;
mod clock;
mod connectivity;
mod engine;
mod events;
mod images;
mod past;
mod seasons;
mod update;

pub use api::{AniListApi, BoxFuture};
pub use caches::{
    SCHEDULE_FUTURE_SECS, SCHEDULE_PAST_SECS, SearchOutcome, SearchSource, matches_local,
    search_key, sort_local,
};
pub use clock::{Clock, SystemClock, TokioClock};
pub use connectivity::{
    Connectivity, ConnectivityTracker, NetworkHint, PROBE_MAX_SECS, PROBE_MIN_SECS,
};
pub use engine::{
    LIST_OWNER_KEY, LIST_PUBLIC_KEY, QueuedEdits, SyncConfig, SyncService, VIEWER_KEY,
};
pub use events::{Activity, AuthState, Result, SyncError, SyncEvent};
pub use images::{
    HttpImages, ImageCache, ImageRequest, ImageResponse, ImageTransport, RETRY_COOLDOWN_SECS,
    file_name_for,
};
pub use past::{past_block, past_missing, past_until};
pub use seasons::{
    SEASON_MAX_MISSING, SeasonOutcome, in_season, review_season, season_key, season_needs_refresh,
};
pub use update::{
    MANIFEST_NAME, MANIFEST_SIG_NAME, RELEASES_REPO, ReleaseAsset, ReleaseInfo, SignedAssets,
    UPDATE_PUBLIC_KEY, UpdateChecker, UpdatePackage, VerifiedUpdate, compare_versions,
    is_allowed_download_url, is_newer, lookup_sha256, parse_latest_release, select_signed_assets,
    verify_manifest_signature,
};
