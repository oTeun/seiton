//! What the engine reports to the UI (pumped into `AppState`), and its error type.

use crate::connectivity::Connectivity;
use seiton_core::AnimeId;
use seiton_store::ServerMergeStats;

/// Authentication state of the AniList account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthState {
    /// No token (a public list may still be read by username).
    LoggedOut,
    LoggedIn,
    /// Token rejected or past its expiry: queued edits wait until the user re-authorizes.
    Expired(String),
}

/// What the engine is doing, for the status bar (NAV-06).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    Idle,
    /// Sending queued edits.
    Pushing {
        remaining: usize,
    },
    /// Downloading the list.
    Synchronizing,
    /// Refreshing cached metadata/schedule.
    Refreshing,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SyncEvent {
    Connectivity(Connectivity),
    Auth(AuthState),
    Activity(Activity),
    /// Queue length changed (sidebar History badge).
    QueueChanged {
        len: usize,
    },
    /// A list entry changed in the store (sent edit folded back, etc.).
    EntryChanged(AnimeId),
    /// The whole list was replaced from the server.
    ListReplaced(ServerMergeStats),
    /// Cached metadata of these anime was refreshed.
    AnimeUpdated(Vec<AnimeId>),
    /// AniList no longer knows this anime (404); its cache and entry were dropped.
    AnimeRemoved {
        id: AnimeId,
        title: String,
    },
    ScheduleUpdated,
    /// A queued edit was rejected; it stays queued and is retried later.
    UpdateFailed {
        anime_id: AnimeId,
        error: String,
    },
    /// An edit was queued while no account is connected ("queued for update").
    QueuedWhileUnauthenticated(AnimeId),
    Error(String),
}

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error(transparent)]
    Store(#[from] seiton_store::StoreError),
    #[error(transparent)]
    AniList(#[from] seiton_anilist::Error),
    #[error(transparent)]
    Mapping(#[from] seiton_mapping::MappingError),
    #[error("not connected to an AniList account")]
    NotLoggedIn,
    #[error("the access token has expired; please re-authorize your account")]
    TokenExpired,
    /// #243: edits made for another AniList account are still queued. Logging in would send
    /// them with this account's token; the user decides (log in as `previous` to send them, or
    /// discard them).
    #[error(
        "{queued} change(s) made as {previous} are still waiting to sync; log in as {previous} \
         to send them, or discard them"
    )]
    AccountSwitch {
        previous: String,
        next: String,
        queued: usize,
    },
    /// The request cannot run right now (a login or an update is in progress); try again.
    #[error("{0}")]
    Busy(&'static str),
}

impl SyncError {
    /// No connectivity (the caller should show cached data).
    pub fn is_offline(&self) -> bool {
        matches!(self, SyncError::AniList(e) if e.is_offline())
    }
}

pub type Result<T> = std::result::Result<T, SyncError>;
