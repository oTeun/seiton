//! AniList token storage in the OS credential store.

use serde::{Deserialize, Serialize};

const SERVICE: &str = "seiton";
const ACCOUNT: &str = "anilist-token";

/// The stored token (mirrors `seiton_anilist::AccessToken`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredToken {
    pub token: String,
    /// Unix seconds; `None` when unknown.
    #[serde(default)]
    pub expires_at: Option<i64>,
}

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("System keyring is unavailable")]
    Unavailable(String),
    #[error("Stored login is unreadable")]
    Corrupt(String),
}

fn entry() -> Result<keyring::Entry, SecretError> {
    keyring::Entry::new(SERVICE, ACCOUNT).map_err(|e| {
        tracing::warn!("Keyring entry unavailable: {e}");
        SecretError::Unavailable(e.to_string())
    })
}

/// The stored token, `None` when there is none.
pub fn load_token() -> Result<Option<StoredToken>, SecretError> {
    match entry()?.get_password() {
        Ok(s) => serde_json::from_str(&s).map(Some).map_err(|e| {
            tracing::warn!("Stored token JSON invalid: {e}");
            SecretError::Corrupt(e.to_string())
        }),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => {
            tracing::warn!("Keyring read failed: {e}");
            Err(SecretError::Unavailable(e.to_string()))
        }
    }
}

pub fn save_token(token: &StoredToken) -> Result<(), SecretError> {
    let json = serde_json::to_string(token).map_err(|e| {
        tracing::warn!("Could not encode token: {e}");
        SecretError::Corrupt(e.to_string())
    })?;
    entry()?.set_password(&json).map_err(|e| {
        tracing::warn!("Keyring write failed: {e}");
        SecretError::Unavailable(e.to_string())
    })
}

/// A named secret (e.g. a torrent client password); `None` when none is stored.
pub fn load_secret(account: &str) -> Result<Option<String>, SecretError> {
    let entry = keyring::Entry::new(SERVICE, account).map_err(|e| {
        tracing::warn!("Keyring entry unavailable: {e}");
        SecretError::Unavailable(e.to_string())
    })?;
    match entry.get_password() {
        Ok(s) => Ok(Some(s)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => {
            tracing::warn!("Keyring read failed: {e}");
            Err(SecretError::Unavailable(e.to_string()))
        }
    }
}

/// Store a named secret; an empty value removes it.
pub fn save_secret(account: &str, value: &str) -> Result<(), SecretError> {
    let entry = keyring::Entry::new(SERVICE, account).map_err(|e| {
        tracing::warn!("Keyring entry unavailable: {e}");
        SecretError::Unavailable(e.to_string())
    })?;
    let r = if value.is_empty() {
        match entry.delete_credential() {
            Err(keyring::Error::NoEntry) => Ok(()),
            r => r,
        }
    } else {
        entry.set_password(value)
    };
    r.map_err(|e| {
        tracing::warn!("Keyring write failed: {e}");
        SecretError::Unavailable(e.to_string())
    })
}

/// Remove the token (no error when there is none).
pub fn delete_token() -> Result<(), SecretError> {
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => {
            tracing::warn!("Keyring delete failed: {e}");
            Err(SecretError::Unavailable(e.to_string()))
        }
    }
}
