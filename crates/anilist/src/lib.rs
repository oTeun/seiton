//! seiton-anilist: AniList GraphQL client for Seiton (SYNC-01/02/05/07/08/10, SRCH-01/02,
//! AIR-*, SET-ADV-01).
//!
//! * [`Client`]: proxy-aware reqwest transport, token bucket rate limiter, 429 backoff, typed
//!   [`Error`]s.
//! * Operations on [`Client`]: viewer, full list, media details, search, airing schedule,
//!   save (dirty fields only) and delete of list entries.
//! * [`convert`]: AniList JSON -> `seiton-core` types.
//! * [`auth`]: browser login with Seiton's AniList client through a loopback listener
//!   (authorization code grant, implicit grant without a client secret), or a pasted token.

pub mod api;
pub mod auth;
mod client;
pub mod convert;
mod error;
pub mod queries;
pub mod ratelimit;
mod types;
pub mod vars;

pub use api::UserRef;
pub use auth::{
    AccessToken, AuthError, Callback, Grant, LoopbackConfig, LoopbackServer, authorize_url,
    exchange_code, parse_pasted_token,
};
pub use client::{Client, ClientConfig, DEFAULT_ENDPOINT, HttpConfig, ProxyConfig, ProxyKind};
pub use convert::ListItem;
pub use error::{Error, ResponseInfo, classify_response, graphql_error_message};
pub use ratelimit::{RateLimitConfig, RateLimiter};
pub use types::{AiringEntry, ExternalLink, FullList, MediaDetails, Page, Viewer};
pub use vars::{AiringQuery, GENRES, SearchParams, Sort, SortKey, save_entry_variables};

pub type Result<T> = std::result::Result<T, Error>;
