//! Local HTTP/1.1 Range server over librqbit's [`librqbit::FileStream`] (#398).
//!
//! Listens on `127.0.0.1` only, on an OS-assigned ephemeral port, protected by a random per-stream
//! token in the URL path, and shuts down as soon as the player closes while leaving the underlying
//! torrent download running. Keeps at most one active `FileStream` per session so replaced Range
//! requests immediately free their blocking spawner permit.

use crate::clients::{ClientError, ClientResult};
use librqbit::api::{Api, TorrentIdOrHash};
use librqbit::{ManagedTorrent, Session};
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::io::SeekFrom;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, watch};

/// Chunk size for streaming from `FileStream` to the local loopback socket.
const CHUNK_BYTES: usize = 64 * 1024;
/// Maximum HTTP request header block we will read from localhost.
const MAX_HEADER_LINES: usize = 64;
/// Maximum HTTP request header size (8 KiB) and read timeout (5 s).
const MAX_HEADER_BYTES: usize = 8 * 1024;
const HEADER_TIMEOUT: Duration = Duration::from_secs(5);

/// Live buffer and transfer stats for an active stream (#401, #412).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreamStats {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub speed_bps: u64,
    pub live_peers: usize,
    pub finished: bool,
    /// Normalized `0.0..=1.0` downloaded ranges across the streamed file (for the seek bar, #412).
    pub segments: Vec<(f32, f32)>,
}

/// A running local HTTP stream for one file of a torrent (#398).
///
/// Dropping or calling [`Self::stop`] shuts down the loopback server and drops any open
/// `FileStream`, while leaving the torrent download running.
pub struct StreamHandle {
    inner: Arc<StreamInner>,
}

impl Drop for StreamHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

struct StreamInner {
    url: String,
    token: String,
    file_name: String,
    torrent: Arc<ManagedTorrent>,
    session: Option<Arc<Session>>,
    file_id: usize,
    total_len: u64,
    closed: AtomicBool,
    shutdown_tx: watch::Sender<bool>,
    active: Mutex<Option<ActiveTransfer>>,
}

struct ActiveTransfer {
    id: u64,
    cancel: Option<oneshot::Sender<()>>,
}

static NEXT_TRANSFER_ID: AtomicU64 = AtomicU64::new(1);

impl StreamHandle {
    /// Start a local HTTP Range server for `file_id` of `torrent`.
    pub async fn start(
        torrent: Arc<ManagedTorrent>,
        session: Option<Arc<Session>>,
        file_id: usize,
        file_name: String,
    ) -> ClientResult<Self> {
        torrent
            .wait_until_initialized()
            .await
            .map_err(|e| ClientError::Other(format!("Torrent not ready to stream: {e}")))?;
        let total_len = torrent
            .with_metadata(|m| m.file_infos.get(file_id).map(|f| f.len))
            .map_err(|e| ClientError::Other(format!("Torrent metadata unavailable: {e}")))?
            .ok_or_else(|| ClientError::Other(format!("File {file_id} not in torrent")))?;

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|e| ClientError::Other(format!("Could not bind local stream server: {e}")))?;
        let addr: SocketAddr = listener
            .local_addr()
            .map_err(|e| ClientError::Other(e.to_string()))?;

        let token = random_token();
        let encoded_name =
            percent_encoding::utf8_percent_encode(&file_name, percent_encoding::NON_ALPHANUMERIC);
        let url = format!("http://127.0.0.1:{}/{token}/{encoded_name}", addr.port());

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let inner = Arc::new(StreamInner {
            url,
            token,
            file_name,
            torrent,
            session,
            file_id,
            total_len,
            closed: AtomicBool::new(false),
            shutdown_tx,
            active: Mutex::new(None),
        });

        let server_inner = inner.clone();
        tokio::spawn(async move {
            accept_loop(listener, server_inner, shutdown_rx).await;
        });

        Ok(Self { inner })
    }

    /// The `http://127.0.0.1:<port>/<token>/<name>` URL to hand to mpv / libmpv.
    pub fn url(&self) -> &str {
        &self.inner.url
    }

    pub fn file_size(&self) -> u64 {
        self.inner.total_len
    }

    /// Stop serving and release any open `FileStream` permit; the torrent keeps downloading.
    pub fn stop(&self) {
        if !self.inner.closed.swap(true, Ordering::AcqRel) {
            if let Ok(mut guard) = self.inner.active.lock()
                && let Some(mut prev) = guard.take()
                && let Some(tx) = prev.cancel.take()
            {
                let _ = tx.send(());
            }
            let _ = self.inner.shutdown_tx.send(true);
        }
    }

    /// Current download progress, speed, live peers and downloaded piece ranges (#401, #412).
    pub fn stats(&self) -> StreamStats {
        let stats = self.inner.torrent.stats();
        let downloaded = stats
            .file_progress
            .get(self.inner.file_id)
            .copied()
            .unwrap_or(0)
            .min(self.inner.total_len);
        let (speed_bps, live_peers) = match &stats.live {
            Some(live) => (
                (live.download_speed.mbps * 1_000_000.0 / 8.0).max(0.0) as u64,
                live.snapshot.peer_stats.live as usize,
            ),
            None => (0, 0),
        };
        let finished = stats.finished || downloaded >= self.inner.total_len;
        let segments = if finished {
            vec![(0.0, 1.0)]
        } else {
            file_piece_segments(
                &self.inner.torrent,
                self.inner.session.as_ref(),
                self.inner.file_id,
                downloaded,
                self.inner.total_len,
            )
        };
        StreamStats {
            downloaded_bytes: downloaded,
            total_bytes: self.inner.total_len,
            speed_bps,
            live_peers,
            finished,
            segments,
        }
    }
}

/// Preload the first half of `file_id` by reading sequentially through `FileStream` up to
/// `file_size / 2` bytes, then dropping the stream so the second half waits until playback (#415).
///
/// Honors `pause` (`true` suspends reads without closing the torrent until unpaused) and `stop`
/// (`true` aborts cleanly). Returns total bytes read.
pub async fn preload_first_half(
    torrent: Arc<ManagedTorrent>,
    file_id: usize,
    mut pause: tokio::sync::watch::Receiver<bool>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) -> Result<u64, String> {
    let total = torrent
        .with_metadata(|m| m.file_infos.get(file_id).map(|f| f.len))
        .map_err(|e| format!("torrent metadata unavailable: {e}"))?
        .ok_or_else(|| format!("file index {file_id} out of range"))?;
    let target = total / 2;
    if target == 0 {
        return Ok(0);
    }
    let mut stream = torrent
        .stream(file_id)
        .await
        .map_err(|e| format!("could not open preload stream: {e}"))?;
    let mut read_total = 0u64;
    let mut buf = vec![0u8; CHUNK_BYTES];
    while read_total < target {
        if *stop.borrow() {
            break;
        }
        while *pause.borrow() {
            tokio::select! {
                res = stop.changed() => {
                    if res.is_err() || *stop.borrow() {
                        return Ok(read_total);
                    }
                }
                res = pause.changed() => {
                    if res.is_err() {
                        return Ok(read_total);
                    }
                }
            }
        }
        let want = ((target - read_total) as usize).min(buf.len());
        let n = tokio::select! {
            biased;
            res = stop.changed() => {
                if res.is_err() || *stop.borrow() {
                    break;
                }
                continue;
            }
            r = stream.read(&mut buf[..want]) => r.map_err(|e| e.to_string())?,
        };
        if n == 0 {
            break;
        }
        read_total += n as u64;
    }
    Ok(read_total)
}

/// Read the torrent's live piece bitfield for `file_id` and merge contiguous downloaded pieces
/// into normalized `0.0..=1.0` segments (#412).
fn file_piece_segments(
    torrent: &ManagedTorrent,
    session: Option<&Arc<Session>>,
    file_id: usize,
    downloaded: u64,
    total_len: u64,
) -> Vec<(f32, f32)> {
    let range = torrent
        .with_metadata(|m| m.file_infos.get(file_id).map(|fi| fi.piece_range.clone()))
        .ok()
        .flatten();
    if let (Some(range), Some(session)) = (range, session) {
        let api = Api::new(session.clone(), None);
        if let Ok((bf, _)) = api.api_dump_haves(TorrentIdOrHash::Id(torrent.id())) {
            let bits = (range.start..range.end)
                .map(|p| bf.get(p as usize).as_deref().copied().unwrap_or(false));
            return merge_piece_segments(bits, (range.end - range.start) as usize);
        }
    }
    if total_len > 0 && downloaded > 0 {
        vec![(0.0, (downloaded as f32 / total_len as f32).clamp(0.0, 1.0))]
    } else {
        Vec::new()
    }
}

/// Merge boolean piece-presence flags into normalized `(start, end)` segments in `0.0..=1.0`.
pub fn merge_piece_segments(bits: impl IntoIterator<Item = bool>, total: usize) -> Vec<(f32, f32)> {
    if total == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut run_start: Option<usize> = None;
    for (i, have) in bits.into_iter().take(total).enumerate() {
        match (have, run_start) {
            (true, None) => run_start = Some(i),
            (false, Some(s)) => {
                out.push((s as f32 / total as f32, i as f32 / total as f32));
                run_start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = run_start {
        out.push((s as f32 / total as f32, 1.0));
    }
    out
}

async fn accept_loop(
    listener: TcpListener,
    inner: Arc<StreamInner>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    loop {
        if *shutdown_rx.borrow() || inner.closed.load(Ordering::Acquire) {
            break;
        }
        let accepted = tokio::select! {
            biased;
            _ = shutdown_rx.changed() => break,
            res = listener.accept() => res,
        };
        let Ok((socket, _)) = accepted else {
            break;
        };
        if inner.closed.load(Ordering::Acquire) {
            break;
        }
        let inner = inner.clone();
        let conn_shutdown = shutdown_rx.clone();
        tokio::spawn(async move {
            let _ = handle_connection(socket, inner, conn_shutdown).await;
        });
    }
}

async fn handle_connection(
    socket: TcpStream,
    inner: Arc<StreamInner>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> std::io::Result<()> {
    let _ = socket.set_nodelay(true);
    let mut reader = BufReader::new(socket);

    // Read HTTP request line + headers with size cap, timeout, and shutdown awareness.
    let mut header_bytes = 0usize;
    let mut request_line = String::new();
    let got = tokio::time::timeout(HEADER_TIMEOUT, async {
        tokio::select! {
            biased;
            _ = shutdown_rx.changed() => Ok(0),
            r = reader.read_line(&mut request_line) => r,
        }
    })
    .await
    .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "header timeout"))??;
    if got == 0 || *shutdown_rx.borrow() {
        return Ok(());
    }
    header_bytes += got;
    if header_bytes > MAX_HEADER_BYTES {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");

    let mut range_header: Option<String> = None;
    for _ in 0..MAX_HEADER_LINES {
        let mut line = String::new();
        let n = tokio::time::timeout(HEADER_TIMEOUT, async {
            tokio::select! {
                biased;
                _ = shutdown_rx.changed() => Ok(0),
                r = reader.read_line(&mut line) => r,
            }
        })
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "header timeout"))??;
        header_bytes += n;
        if n == 0 || *shutdown_rx.borrow() || header_bytes > MAX_HEADER_BYTES {
            break;
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, val)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("range")
        {
            range_header = Some(val.trim().to_string());
        }
    }
    if *shutdown_rx.borrow() || header_bytes > MAX_HEADER_BYTES {
        return Ok(());
    }

    let mut socket = reader.into_inner();
    if method != "GET" && method != "HEAD" {
        write_error(&mut socket, "405 Method Not Allowed", None).await?;
        return Ok(());
    }
    let expected_prefix = format!("/{}/", inner.token);
    if !path.starts_with(&expected_prefix) {
        write_error(&mut socket, "404 Not Found", None).await?;
        return Ok(());
    }

    let total = inner.total_len;
    let content_type = content_type_for_name(&inner.file_name);
    let (status, start, end) = match range_header.as_deref() {
        Some(hdr) => match parse_range(hdr, total) {
            Some((s, e)) => ("206 Partial Content", s, e),
            None => {
                write_error(
                    &mut socket,
                    "416 Range Not Satisfiable",
                    Some(&format!("Content-Range: bytes */{total}\r\n")),
                )
                .await?;
                return Ok(());
            }
        },
        None => {
            if total == 0 {
                ("200 OK", 0, 0)
            } else {
                ("200 OK", 0, total - 1)
            }
        }
    };
    let len = if total == 0 { 0 } else { end - start + 1 };

    let mut headers = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Accept-Ranges: bytes\r\n\
         Content-Length: {len}\r\n\
         Connection: close\r\n"
    );
    if status.starts_with("206") {
        headers.push_str(&format!("Content-Range: bytes {start}-{end}/{total}\r\n"));
    }
    headers.push_str("\r\n");
    socket.write_all(headers.as_bytes()).await?;
    if method == "HEAD" || len == 0 {
        socket.flush().await?;
        return Ok(());
    }

    // Cancel any superseded transfer first so its FileStream drops its spawner permit (#398).
    let transfer_id = NEXT_TRANSFER_ID.fetch_add(1, Ordering::Relaxed);
    let (cancel_tx, mut cancel_rx) = oneshot::channel();
    if let Ok(mut guard) = inner.active.lock()
        && let Some(mut prev) = guard.replace(ActiveTransfer {
            id: transfer_id,
            cancel: Some(cancel_tx),
        })
        && let Some(tx) = prev.cancel.take()
    {
        let _ = tx.send(());
    }

    // RAII guard clears our slot when this transfer ends.
    struct ActiveGuard {
        inner: Arc<StreamInner>,
        id: u64,
    }
    impl Drop for ActiveGuard {
        fn drop(&mut self) {
            if let Ok(mut guard) = self.inner.active.lock()
                && guard.as_ref().is_some_and(|a| a.id == self.id)
            {
                *guard = None;
            }
        }
    }
    let _guard = ActiveGuard {
        inner: inner.clone(),
        id: transfer_id,
    };

    if *shutdown_rx.borrow() || inner.closed.load(Ordering::Acquire) {
        return Ok(());
    }
    let stream = tokio::select! {
        biased;
        _ = &mut cancel_rx => return Ok(()),
        _ = shutdown_rx.changed() => return Ok(()),
        s = inner.torrent.clone().stream(inner.file_id) => match s {
            Ok(s) => s,
            Err(_) => return Ok(()),
        },
    };
    let mut stream = stream;
    if start > 0 {
        stream.seek(SeekFrom::Start(start)).await?;
    }

    let mut remaining = len;
    let mut buf = vec![0u8; CHUNK_BYTES];
    while remaining > 0 {
        if *shutdown_rx.borrow() || inner.closed.load(Ordering::Acquire) {
            break;
        }
        let want = (remaining as usize).min(buf.len());
        let read = tokio::select! {
            biased;
            _ = &mut cancel_rx => break,
            _ = shutdown_rx.changed() => break,
            r = stream.read(&mut buf[..want]) => r?,
        };
        if read == 0 {
            break;
        }
        // Race socket write against cancellation/shutdown so a paused player cannot pin the
        // FileStream permit after `stop()` or a superseding seek.
        tokio::select! {
            biased;
            _ = &mut cancel_rx => break,
            _ = shutdown_rx.changed() => break,
            w = socket.write_all(&buf[..read]) => w?,
        }
        remaining -= read as u64;
    }
    let _ = socket.flush().await;
    Ok(())
}

async fn write_error(
    socket: &mut TcpStream,
    status: &str,
    extra: Option<&str>,
) -> std::io::Result<()> {
    let extra = extra.unwrap_or("");
    let resp =
        format!("HTTP/1.1 {status}\r\n{extra}Content-Length: 0\r\nConnection: close\r\n\r\n");
    socket.write_all(resp.as_bytes()).await?;
    socket.flush().await
}

/// Generate a 128-bit random hex token seeded from OS entropy via `std`'s `RandomState`.
fn random_token() -> String {
    let a = RandomState::new().hash_one(0x7365_6974_6f6e_0001u64);
    let b = RandomState::new().hash_one(0x7365_6974_6f6e_0002u64);
    format!("{a:016x}{b:016x}")
}

/// Parse an HTTP `Range: bytes=...` header against a file of `total` bytes.
/// Returns inclusive `(start, end)` bounds, or `None` when invalid or unsatisfiable.
pub fn parse_range(header: &str, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let spec = header.trim().strip_prefix("bytes=")?;
    // Single range only (players request one range at a time).
    let first = spec.split(',').next()?.trim();
    let (lhs, rhs) = first.split_once('-')?;
    let (lhs, rhs) = (lhs.trim(), rhs.trim());
    if lhs.is_empty() {
        // Suffix range: `bytes=-500` (last 500 bytes).
        let suffix: u64 = rhs.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1));
    }
    let start: u64 = lhs.parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if rhs.is_empty() {
        total - 1
    } else {
        rhs.parse::<u64>().ok()?.min(total - 1)
    };
    (start <= end).then_some((start, end))
}

pub fn content_type_for_name(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "mkv" => "video/x-matroska",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "ts" | "m2ts" => "video/mp2t",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin::engine::tests::{local_engine, seed};
    use librqbit::{AddTorrent, AddTorrentOptions};
    use std::time::Duration;
    use tempfile::tempdir;

    #[test]
    fn parse_range_handles_open_closed_suffix_and_invalid() {
        assert_eq!(parse_range("bytes=0-99", 1000), Some((0, 99)));
        assert_eq!(parse_range("bytes=500-", 1000), Some((500, 999)));
        assert_eq!(parse_range("bytes=900-2000", 1000), Some((900, 999)));
        assert_eq!(parse_range("bytes=-128", 1000), Some((872, 999)));
        assert_eq!(parse_range("bytes=-5000", 1000), Some((0, 999)));
        assert_eq!(parse_range("bytes=1000-", 1000), None);
        assert_eq!(parse_range("bytes=200-100", 1000), None);
        assert_eq!(parse_range("bytes=-0", 1000), None);
        assert_eq!(parse_range("items=0-10", 1000), None);
        assert_eq!(parse_range("bytes=0-0", 0), None);
    }

    #[test]
    fn merge_piece_segments_coalesces_disjoint_runs() {
        let bits = [
            true, true, false, false, true, false, true, true, true, false,
        ];
        let segs = merge_piece_segments(bits, 10);
        assert_eq!(segs.len(), 3);
        assert!((segs[0].0 - 0.0).abs() < 1e-5 && (segs[0].1 - 0.2).abs() < 1e-5);
        assert!((segs[1].0 - 0.4).abs() < 1e-5 && (segs[1].1 - 0.5).abs() < 1e-5);
        assert!((segs[2].0 - 0.6).abs() < 1e-5 && (segs[2].1 - 0.9).abs() < 1e-5);
    }

    /// #398: end-to-end test streaming from a local peer, including a Range seek to the end
    /// (like MKV Cues) and middle, and verifying the download continues after stopping the stream.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stream_from_local_peer_with_range_and_seek() {
        let dir = tempdir().unwrap();
        let seed_files = dir.path().join("seed");
        let leech_files = dir.path().join("leech");
        std::fs::create_dir_all(&seed_files).unwrap();
        std::fs::create_dir_all(&leech_files).unwrap();

        // 256 KiB deterministic payload across multiple pieces.
        let payload: Vec<u8> = (0..262_144u32)
            .map(|i| ((i.wrapping_mul(31) ^ (i >> 7)) & 0xff) as u8)
            .collect();
        let mkv_path = seed_files.join("Show - 01.mkv");
        std::fs::write(&mkv_path, &payload).unwrap();

        let seeder = local_engine(&dir.path().join("seeder-state")).await;
        let torrent_bytes = seed(&seeder, &mkv_path, &seed_files).await;
        let peer = SocketAddr::from((Ipv4Addr::LOCALHOST, seeder.listen_port().unwrap()));

        let leecher = local_engine(&dir.path().join("leecher-state")).await;
        let handle = leecher
            .session
            .add_torrent(
                AddTorrent::from_bytes(torrent_bytes),
                Some(AddTorrentOptions {
                    output_folder: Some(leech_files.to_str().unwrap().to_owned()),
                    overwrite: true,
                    initial_peers: Some(vec![peer]),
                    ..Default::default()
                }),
            )
            .await
            .unwrap()
            .into_handle()
            .unwrap();

        let stream = StreamHandle::start(
            handle.clone(),
            Some(leecher.session.clone()),
            0,
            "Show - 01.mkv".into(),
        )
        .await
        .unwrap();
        assert!(stream.url().starts_with("http://127.0.0.1:"));

        let client = reqwest::Client::new();

        // 1. HEAD returns total length and Accept-Ranges.
        let head = client.head(stream.url()).send().await.unwrap();
        assert_eq!(head.status(), 200);
        assert_eq!(head.headers().get("accept-ranges").unwrap(), "bytes");
        assert_eq!(
            head.headers().get("content-length").unwrap(),
            &payload.len().to_string()
        );

        // 2. Seek to tail (simulating mpv reading MKV Cues at end of file).
        let tail_start = payload.len() - 4096;
        let tail_resp = client
            .get(stream.url())
            .header("Range", format!("bytes={tail_start}-"))
            .send()
            .await
            .unwrap();
        assert_eq!(tail_resp.status(), 206);
        let tail_bytes = tail_resp.bytes().await.unwrap();
        assert_eq!(&tail_bytes[..], &payload[tail_start..]);

        // 3. Seek to middle range.
        let mid_resp = client
            .get(stream.url())
            .header("Range", "bytes=65536-81919")
            .send()
            .await
            .unwrap();
        assert_eq!(mid_resp.status(), 206);
        let mid_bytes = mid_resp.bytes().await.unwrap();
        assert_eq!(&mid_bytes[..], &payload[65536..=81919]);

        // 4. Wrong token is rejected.
        let port = reqwest::Url::parse(stream.url()).unwrap().port().unwrap();
        let bad = client
            .get(format!("http://127.0.0.1:{port}/wrongtoken/Show.mkv"))
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), 404);

        // 5. Stopping the stream closes the HTTP server while the torrent finishes downloading.
        stream.stop();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(client.head(stream.url()).send().await.is_err());

        tokio::time::timeout(Duration::from_secs(10), handle.wait_until_completed())
            .await
            .unwrap()
            .unwrap();

        seeder.stop().await;
        leecher.stop().await;
    }

    #[tokio::test]
    async fn preload_first_half_stops_at_midpoint() {
        let dir = tempfile::tempdir().unwrap();
        let seed_files = dir.path().join("seed");
        let leech_files = dir.path().join("leech");
        std::fs::create_dir_all(&seed_files).unwrap();
        std::fs::create_dir_all(&leech_files).unwrap();

        let payload: Vec<u8> = (0..262_144u32).map(|i| (i & 0xff) as u8).collect();
        let mkv_path = seed_files.join("Show - 02.mkv");
        std::fs::write(&mkv_path, &payload).unwrap();

        let seeder = local_engine(&dir.path().join("seeder-state")).await;
        let torrent_bytes = seed(&seeder, &mkv_path, &seed_files).await;
        let peer = SocketAddr::from((Ipv4Addr::LOCALHOST, seeder.listen_port().unwrap()));

        let leecher = local_engine(&dir.path().join("leecher-state")).await;
        // Select no files up front (`only_files: Some(vec![])`) so only the FileStream reads the
        // first half (#415 notes).
        let handle = leecher
            .session
            .add_torrent(
                AddTorrent::from_bytes(torrent_bytes),
                Some(AddTorrentOptions {
                    output_folder: Some(leech_files.to_str().unwrap().to_owned()),
                    overwrite: true,
                    only_files: Some(Vec::new()),
                    initial_peers: Some(vec![peer]),
                    ..Default::default()
                }),
            )
            .await
            .unwrap()
            .into_handle()
            .unwrap();

        let (_pause_tx, pause_rx) = tokio::sync::watch::channel(false);
        let (_stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let bytes = tokio::time::timeout(
            Duration::from_secs(10),
            preload_first_half(handle.clone(), 0, pause_rx, stop_rx),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(bytes, (payload.len() / 2) as u64);

        seeder.stop().await;
        leecher.stop().await;
    }
}
