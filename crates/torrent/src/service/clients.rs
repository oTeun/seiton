//! Torrent client calls: connection test, file lists and transfers (15.4).

use super::{TorrentService, TransferAction};
use crate::clients::{ClientBackend, ClientError, ClientTorrent};
use crate::download::validate_torrent_response;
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
        if link.is_empty() || link.starts_with("magnet:") {
            return Err("File selection is unavailable for magnet links.".into());
        }
        let req = HttpRequest {
            max_bytes: 5 * 1024 * 1024,
            ..HttpRequest::get(link).header("Accept", "application/x-bittorrent, */*")
        };
        let resp = self.inner.http.send(req).await.map_err(|e| e.to_string())?;
        validate_torrent_response(
            link,
            resp.status,
            resp.header("content-type"),
            resp.header("content-disposition").is_some(),
            &resp.body,
        )
        .map(|m| m.files)
        .map_err(|e| e.message().to_string())
    }

    /// Torrents in the configured API client (15.4 "Transfers"); `Ok(None)` when the
    /// client is an external application.
    pub async fn transfers(&self) -> Result<Option<Vec<ClientTorrent>>, String> {
        let kind = self.settings_snapshot().download.client;
        let Some(client) = self.client_for(kind) else {
            return Ok(None);
        };
        client.list().await.map(Some).map_err(|e| e.to_string())
    }

    /// Pause, resume or remove (keeping the files) a transfer of the API client.
    pub async fn transfer_action(
        &self,
        hash: String,
        action: TransferAction,
    ) -> Result<(), String> {
        let kind = self.settings_snapshot().download.client;
        let client = self
            .client_for(kind)
            .ok_or("Not supported by this torrent client.")?;
        let r = match action {
            TransferAction::Pause => client.pause(vec![hash]).await,
            TransferAction::Resume => client.resume(vec![hash]).await,
            TransferAction::Remove => client.remove(vec![hash], false).await,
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
