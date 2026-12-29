//! Torrent client calls: connection test, file lists and transfers (15.4).

use super::{TorrentService, TransferAction};
use crate::clients::{ClientBackend, ClientError, ClientTorrent};
use crate::download::validate_torrent_response;
#[cfg(feature = "builtin-client")]
use crate::download::{DownloadRequest, DownloadState};
use crate::net::HttpRequest;
use crate::settings::ClientKind;
use std::sync::Arc;

impl TorrentService {
    /// "Test connection" for an API client: version or error text.
    pub async fn test_client(&self, kind: ClientKind) -> Result<String, String> {
        self.check_client(kind).await.map_err(|e| e.to_string())
    }

    /// [`Self::test_client`] keeping the kind of failure, so the setup helper can tell
    /// "not running" from "asks for a login".
    pub async fn check_client(&self, kind: ClientKind) -> Result<String, ClientError> {
        let client = self
            .client_for(kind)
            .ok_or_else(|| ClientError::Other("Not supported by this torrent client.".into()))?;
        client.test().await
    }

    /// Files inside a `.torrent` link ("Select files...", 14.6). Magnets have no list.
    pub async fn torrent_files(
        &self,
        link: &str,
    ) -> Result<Vec<crate::magnet::TorrentFileEntry>, String> {
        self.torrent_files_cached("", link).await
    }

    /// Files inside a `.torrent`, checking the SQLite cache by `info_hash` first so already
    /// inspected torrents open instantaneously without another HTTP request. That request goes
    /// the way the download would.
    pub async fn torrent_files_cached(
        &self,
        info_hash: &str,
        link: &str,
    ) -> Result<Vec<crate::magnet::TorrentFileEntry>, String> {
        let norm = crate::magnet::normalize_hash(info_hash);
        if let Some(hash) = &norm
            && let Ok(Some(files)) = self.inner.db.cached_torrent_files(hash)
        {
            return Ok(files);
        }
        if link.is_empty() || link.starts_with("magnet:") {
            return Err("File selection is unavailable for magnet links.".into());
        }
        let req = HttpRequest {
            max_bytes: 5 * 1024 * 1024,
            ..HttpRequest::get(link).header("Accept", "application/x-bittorrent, */*")
        };
        let client = self.settings_snapshot().download.client;
        let resp = self.fetch_for(client, req).await;
        let resp = resp.map_err(|e| e.to_string())?;
        let meta = validate_torrent_response(
            link,
            resp.status,
            resp.header("content-type"),
            resp.header("content-disposition").is_some(),
            &resp.body,
        )
        .map_err(|e| e.message().to_string())?;
        let now = self.now();
        let _ = self
            .inner
            .db
            .put_torrent_files_cache(&meta.info_hash, &meta.files, now);
        if let Some(hash) = &norm
            && *hash != meta.info_hash
        {
            let _ = self
                .inner
                .db
                .put_torrent_files_cache(hash, &meta.files, now);
        }
        Ok(meta.files)
    }

    /// Torrents in an API client (15.4 "Transfers"); `Ok(None)` for an external application.
    /// The caller names the client, so a list never passes for that of another one.
    pub async fn transfers(
        &self,
        kind: ClientKind,
    ) -> Result<Option<Vec<ClientTorrent>>, ClientError> {
        let Some(client) = self.client_for(kind) else {
            return Ok(None);
        };
        let mut list = client.list().await?;
        // It answers: downloads that wait for it can go on (#285).
        self.client_reachable(kind);
        self.apply_pending_removals_with_list(kind, client.as_ref(), &mut list)
            .await;
        self.state().last_transfers.insert(kind, list.clone());
        let hashes: Vec<&str> = list.iter().map(|t| t.hash.as_str()).collect();
        self.report(
            self.inner
                .db
                .prune_client_downloads(kind, &hashes, self.now()),
        );
        self.resolve_unknown_episodes(kind, client.as_ref(), &list)
            .await;
        Ok(Some(list))
    }

    /// Files of a torrent already in `kind`.
    pub async fn client_files(
        &self,
        kind: ClientKind,
        hash: String,
    ) -> Result<Vec<crate::clients::ClientFile>, String> {
        let client = self
            .client_for(kind)
            .ok_or("Not supported by this torrent client.")?;
        client.files(hash).await.map_err(|e| e.to_string())
    }

    /// Torrents of the built-in client, whichever client is selected: they go on after a switch.
    /// Changes come as [`super::TorrentEvent::Transfers`].
    pub fn builtin_transfers(&self) -> Result<Vec<ClientTorrent>, String> {
        #[cfg(feature = "builtin-client")]
        return self.inner.builtin.torrents().map_err(|e| e.to_string());
        #[cfg(not(feature = "builtin-client"))]
        Ok(Vec::new())
    }

    /// Why the built-in client does not run while it has something to do, whichever client is
    /// selected. Changes come as [`super::TorrentEvent::ClientWaitChanged`] or `DownloadsChanged`.
    pub fn builtin_error(&self) -> Option<String> {
        #[cfg(feature = "builtin-client")]
        return self.inner.builtin.engine_error().or_else(|| {
            // It does not get a torrent whose `.torrent` cannot be fetched.
            let why = self.inner.builtin.blocked()?;
            let waits = |d: &DownloadRequest| {
                d.client == ClientKind::Builtin
                    && d.state == DownloadState::Queued
                    && d.last_error.as_deref() == Some(why)
            };
            self.downloads().iter().any(waits).then(|| why.into())
        });
        #[cfg(not(feature = "builtin-client"))]
        None
    }

    /// Do `action` with torrents of a client. Two clients can have the same torrent, so the
    /// hashes alone do not say which one is meant.
    pub async fn transfer_action(
        &self,
        kind: ClientKind,
        hashes: Vec<String>,
        action: TransferAction,
    ) -> Result<(), String> {
        let client = self
            .client_for(kind)
            .ok_or("Not supported by this torrent client.")?;
        #[cfg(feature = "builtin-client")]
        let hashes = if kind == ClientKind::Builtin && action == TransferAction::Resume {
            let hashes = hashes.into_iter();
            hashes.filter(|h| !self.keep_preload(h)).collect()
        } else {
            hashes
        };
        let r = match action {
            TransferAction::Pause => client.pause(hashes).await,
            TransferAction::Resume => client.resume(hashes).await,
            TransferAction::Remove => client.remove(hashes, false).await,
            TransferAction::RemoveWithFiles => client.remove(hashes, true).await,
        };
        r.map_err(|e| e.to_string())
    }

    /// Files the built-in client has not completely: not for the library yet (#361).
    pub fn unfinished_files(&self) -> Vec<String> {
        #[cfg(feature = "builtin-client")]
        return self.inner.builtin.unfinished_files();
        #[cfg(not(feature = "builtin-client"))]
        Vec::new()
    }

    /// The API client for `kind`, cached per settings (#6).
    pub(super) fn client_for(&self, kind: ClientKind) -> Option<Arc<dyn ClientBackend>> {
        #[cfg(feature = "builtin-client")]
        if kind == ClientKind::Builtin {
            return Some(Arc::new(self.inner.builtin.clone()));
        }
        let (clients, secrets) = {
            let st = self.state();
            (st.settings.clients.clone(), st.secrets.clone())
        };
        self.inner
            .clients
            .get(&self.inner.local_http, kind, &clients, &secrets)
    }
}
