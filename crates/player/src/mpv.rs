//! mpv JSON IPC (DET-01, DET-13): connection manager over a Windows named pipe or a Unix
//! socket, `observe_property` on the properties recognition and the update session need, and a
//! pure fold of mpv's messages into [`PlayerEvent`]s. Opens files in the mpv it is connected to
//! ([`Load`]).

use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

/// Properties observed, with their observe ids.
const OBSERVED: [(u64, &str); 6] = [
    (1, "path"),
    (2, "media-title"),
    (3, "time-pos"),
    (4, "duration"),
    (5, "pause"),
    (6, "idle-active"),
];

/// Request id of the first [`Load`] of a connection.
const FIRST_LOAD: u64 = 100;

/// Open a file in the connected mpv (#431). `done` hears whether mpv took it; it is dropped
/// when no mpv is connected.
#[derive(Debug)]
pub struct Load {
    pub path: String,
    /// Seconds to start at.
    pub start: f64,
    pub done: tokio::sync::oneshot::Sender<bool>,
}

impl Load {
    /// `loadfile` with named arguments: their order differs between mpv versions. The start is
    /// always given, or mpv takes the `--start` it was launched with. A paused mpv plays on, and a
    /// minimized one comes back to the front. Only the answer to `loadfile` counts.
    fn commands(&self, request: u64) -> String {
        let load = json!({
            "command": {
                "name": "loadfile",
                "url": self.path,
                "flags": "replace",
                "options": { "start": format!("{:.1}", self.start.max(0.0)) },
            },
            "request_id": request,
        });
        let play = json!({ "command": ["set_property", "pause", false] });
        let show = json!({ "command": ["set_property", "window-minimized", false] });
        format!("{load}\n{play}\n{show}\n")
    }
}

/// The answer to request `id` in a line from mpv, if it is one.
fn reply(line: &str) -> Option<(u64, bool)> {
    let v: Value = serde_json::from_str(line).ok()?;
    let error = v.get("error")?.as_str()?;
    Some((v.get("request_id")?.as_u64()?, error == "success"))
}

/// What the player is doing, as the session and recognition need it.
#[derive(Clone, Debug, PartialEq)]
pub enum PlayerEvent {
    /// Connected to an mpv instance.
    Connected,
    /// A file (or stream) started: full path (or URL) and `media-title`.
    MediaChanged {
        path: Option<String>,
        title: Option<String>,
    },
    /// Playback position, seconds.
    Position {
        time_pos: f64,
        duration: f64,
    },
    Paused(bool),
    /// Nothing is playing any more (file ended, idle, stopped).
    Stopped,
    /// The player closed or the connection dropped.
    Disconnected,
}

/// Accumulated player state; [`MpvState::apply`] turns one IPC message into events.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MpvState {
    pub path: Option<String>,
    pub title: Option<String>,
    pub time_pos: Option<f64>,
    pub duration: Option<f64>,
    pub paused: bool,
    pub idle: bool,
}

impl MpvState {
    /// Fold one JSON line from mpv (events and property changes; command replies ignored).
    pub fn apply(&mut self, line: &str) -> Vec<PlayerEvent> {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        match v.get("event").and_then(Value::as_str) {
            Some("property-change") => {}
            Some("end-file") | Some("idle") => return self.stop(),
            _ => return Vec::new(),
        }
        let data = v.get("data").cloned().unwrap_or(Value::Null);
        match v.get("name").and_then(Value::as_str).unwrap_or_default() {
            "path" => {
                let path = data.as_str().map(str::to_owned).filter(|p| !p.is_empty());
                if path == self.path {
                    return Vec::new();
                }
                self.path = path;
                self.time_pos = None;
                self.duration = None;
                match &self.path {
                    Some(_) => vec![self.media_changed()],
                    None => self.stop(),
                }
            }
            "media-title" => {
                let title = data.as_str().map(str::to_owned).filter(|t| !t.is_empty());
                if title == self.title {
                    return Vec::new();
                }
                self.title = title;
                // Streams without a path are recognized by title only.
                if self.path.is_none() && self.title.is_some() && !self.idle {
                    vec![self.media_changed()]
                } else {
                    Vec::new()
                }
            }
            "time-pos" => {
                self.time_pos = data.as_f64();
                self.position()
            }
            "duration" => {
                self.duration = data.as_f64();
                self.position()
            }
            "pause" => {
                let p = data.as_bool().unwrap_or(false);
                if p == self.paused {
                    return Vec::new();
                }
                self.paused = p;
                vec![PlayerEvent::Paused(p)]
            }
            "idle-active" => {
                self.idle = data.as_bool().unwrap_or(false);
                if self.idle { self.stop() } else { Vec::new() }
            }
            _ => Vec::new(),
        }
    }

    fn media_changed(&self) -> PlayerEvent {
        PlayerEvent::MediaChanged {
            path: self.path.clone(),
            title: self.title.clone(),
        }
    }

    fn position(&self) -> Vec<PlayerEvent> {
        match (self.time_pos, self.duration) {
            (Some(t), Some(d)) if d > 0.0 => vec![PlayerEvent::Position {
                time_pos: t,
                duration: d,
            }],
            _ => Vec::new(),
        }
    }

    fn stop(&mut self) -> Vec<PlayerEvent> {
        let was_playing = self.path.is_some() || self.title.is_some();
        self.path = None;
        self.title = None;
        self.time_pos = None;
        self.duration = None;
        if was_playing {
            vec![PlayerEvent::Stopped]
        } else {
            Vec::new()
        }
    }
}

/// The `--input-ipc-server` value for a pipe/socket name: `\\.\pipe\<name>` on Windows,
/// `<runtime dir or temp>/<name>` elsewhere.
pub fn ipc_path(name: &str) -> String {
    #[cfg(windows)]
    {
        format!(r"\\.\pipe\{name}")
    }
    #[cfg(not(windows))]
    {
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        dir.join(name).to_string_lossy().into_owned()
    }
}

/// The observe commands sent after connecting.
pub fn observe_commands() -> String {
    OBSERVED
        .iter()
        .map(|(id, name)| json!({ "command": ["observe_property", id, name] }).to_string() + "\n")
        .collect()
}

async fn serve<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    first: &mut Option<Load>,
    loads: &async_channel::Receiver<Load>,
    events: &async_channel::Sender<PlayerEvent>,
) -> std::io::Result<()> {
    let (read, mut write) = tokio::io::split(stream);
    write.write_all(observe_commands().as_bytes()).await?;
    write.flush().await?;
    let _ = events.send(PlayerEvent::Connected).await;
    let mut state = MpvState::default();
    let mut lines = BufReader::new(read).lines();
    // Loads mpv has not answered yet, by request id.
    let mut waiting = Vec::new();
    let mut request = FIRST_LOAD;
    let result = loop {
        let mut load = first.take();
        let mut line = Ok(None);
        if load.is_none() {
            tokio::select! {
                next = lines.next_line() => line = next,
                Ok(next) = loads.recv() => load = Some(next),
            }
        }
        if let Some(load) = load {
            request += 1;
            if let Err(e) = write.write_all(load.commands(request).as_bytes()).await {
                break Err(e);
            }
            waiting.push((request, load.done));
            continue;
        }
        match line {
            Ok(Some(line)) => {
                if let Some((id, ok)) = reply(&line)
                    && let Some(at) = waiting.iter().position(|(r, _)| *r == id)
                {
                    let _ = waiting.swap_remove(at).1.send(ok);
                }
                for ev in state.apply(&line) {
                    if events.send(ev).await.is_err() {
                        return Ok(());
                    }
                }
            }
            Ok(None) => break Ok(()),
            Err(e) => break Err(e),
        }
    };
    let _ = events.send(PlayerEvent::Disconnected).await;
    result
}

#[cfg(windows)]
async fn connect_and_serve(
    path: &str,
    first: &mut Option<Load>,
    loads: &async_channel::Receiver<Load>,
    events: &async_channel::Sender<PlayerEvent>,
) -> std::io::Result<()> {
    let pipe = tokio::net::windows::named_pipe::ClientOptions::new().open(path)?;
    serve(pipe, first, loads, events).await
}

#[cfg(unix)]
async fn connect_and_serve(
    path: &str,
    first: &mut Option<Load>,
    loads: &async_channel::Receiver<Load>,
    events: &async_channel::Sender<PlayerEvent>,
) -> std::io::Result<()> {
    let sock = tokio::net::UnixStream::connect(path).await?;
    serve(sock, first, loads, events).await
}

/// Where and how often [`watch`] looks for mpv: the IPC name (SET-MPV-01) and the poll
/// interval.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchConfig {
    pub name: String,
    pub poll: Duration,
}

/// Connect to mpv at `ipc_path(config.name)` whenever it is running and forward its events;
/// retries every `config.poll` while no mpv is listening (DET-01). Runs until the receiver of
/// `events` is dropped.
///
/// The config is re-read before every connection attempt, and a change ends the wait at once,
/// so editing the IPC name applies without a restart (#239). A connection that
/// is already open stays on the mpv it found until that mpv closes.
///
/// `loads` go to the connected mpv. Without one the next attempt is made at once (mpv may have just
/// started); when that fails too the load is dropped, and the sender can start an mpv instead.
pub async fn watch(
    mut config: tokio::sync::watch::Receiver<WatchConfig>,
    loads: async_channel::Receiver<Load>,
    events: async_channel::Sender<PlayerEvent>,
) {
    let mut load = None;
    loop {
        if events.is_closed() {
            return;
        }
        let WatchConfig { name, poll } = config.borrow_and_update().clone();
        match connect_and_serve(&ipc_path(&name), &mut load, &loads, &events).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::debug!("mpv ipc: {e}"),
        }
        let wait = async {
            tokio::select! {
                () = tokio::time::sleep(poll) => {}
                changed = config.changed() => {
                    // The sender is gone: the config can no longer change, keep polling.
                    if changed.is_err() {
                        tokio::time::sleep(poll).await;
                    }
                }
            }
        };
        // Not taken: no mpv is listening.
        load = None;
        tokio::select! {
            () = wait => {}
            Ok(next) = loads.recv() => load = Some(next),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(name: &str, data: Value) -> String {
        json!({"event": "property-change", "id": 1, "name": name, "data": data}).to_string()
    }

    /// #239: a new IPC name is picked up at once, not after the (long) poll interval.
    #[cfg(unix)]
    #[tokio::test(flavor = "current_thread")]
    async fn follows_a_changed_ipc_name_without_waiting_for_the_poll() {
        let id = std::process::id();
        let old = format!("seiton-test-old-{id}");
        let new = format!("seiton-test-new-{id}");
        let new_path = ipc_path(&new);
        let _ = std::fs::remove_file(&new_path);
        let (cfg, cfg_rx) = tokio::sync::watch::channel(WatchConfig {
            name: old,
            poll: Duration::from_secs(600),
        });
        let (tx, rx) = async_channel::unbounded();
        let watcher = tokio::spawn(watch(cfg_rx, async_channel::unbounded().1, tx));
        // Let the watcher miss the old name and start its long wait.
        tokio::time::sleep(Duration::from_millis(50)).await;

        let listener = tokio::net::UnixListener::bind(&new_path).expect("bind test socket");
        cfg.send_replace(WatchConfig {
            name: new,
            poll: Duration::from_secs(600),
        });
        let accepted = tokio::time::timeout(Duration::from_secs(5), listener.accept()).await;
        let event = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await;
        watcher.abort();
        let _ = std::fs::remove_file(&new_path);

        assert!(
            matches!(accepted, Ok(Ok(_))),
            "no connection to the new name"
        );
        assert_eq!(
            event.ok().and_then(Result::ok),
            Some(PlayerEvent::Connected)
        );
    }

    #[test]
    fn folds_property_changes() {
        let mut s = MpvState::default();
        assert!(s.apply(&change("pause", json!(false))).is_empty());
        assert_eq!(
            s.apply(&change("path", json!("E:/Anime/Show - 01.mkv"))),
            vec![PlayerEvent::MediaChanged {
                path: Some("E:/Anime/Show - 01.mkv".into()),
                title: None
            }]
        );
        // Same path again (mpv repeats on reconnect): nothing new.
        assert!(
            s.apply(&change("path", json!("E:/Anime/Show - 01.mkv")))
                .is_empty()
        );
        assert!(
            s.apply(&change("time-pos", json!(12.5))).is_empty(),
            "no duration yet"
        );
        assert_eq!(
            s.apply(&change("duration", json!(1440.0))),
            vec![PlayerEvent::Position {
                time_pos: 12.5,
                duration: 1440.0
            }]
        );
        assert_eq!(
            s.apply(&change("pause", json!(true))),
            vec![PlayerEvent::Paused(true)]
        );
        assert_eq!(
            s.apply(r#"{"event":"end-file","reason":"eof"}"#),
            vec![PlayerEvent::Stopped]
        );
        assert!(s.apply(r#"{"event":"end-file"}"#).is_empty(), "stops once");
    }

    #[test]
    fn streams_use_the_title() {
        let mut s = MpvState::default();
        assert_eq!(
            s.apply(&change("media-title", json!("Frieren - 03"))),
            vec![PlayerEvent::MediaChanged {
                path: None,
                title: Some("Frieren - 03".into())
            }]
        );
        assert_eq!(
            s.apply(&change("idle-active", json!(true))),
            vec![PlayerEvent::Stopped]
        );
    }

    #[test]
    fn ignores_replies_and_garbage() {
        let mut s = MpvState::default();
        assert!(
            s.apply(r#"{"data":null,"request_id":0,"error":"success"}"#)
                .is_empty()
        );
        assert!(s.apply("not json").is_empty());
        assert_eq!(observe_commands().lines().count(), 6);
    }

    /// #431: the next episode opens in the mpv that is connected, where it stopped.
    #[tokio::test(flavor = "current_thread")]
    async fn loads_into_the_connected_mpv() {
        let (ours, mpv) = tokio::io::duplex(4096);
        let (tx, events) = async_channel::unbounded();
        let (load_tx, loads) = async_channel::unbounded();
        let served = tokio::spawn(async move { serve(ours, &mut None, &loads, &tx).await });
        assert_eq!(events.recv().await, Ok(PlayerEvent::Connected));
        let (done, taken) = tokio::sync::oneshot::channel();
        let load = Load {
            path: "/Show - 02.mkv".into(),
            start: 61.25,
            done,
        };
        load_tx.send(load).await.unwrap();

        let (read, mut write) = tokio::io::split(mpv);
        let mut lines = BufReader::new(read).lines();
        let sent: Value = loop {
            let line = lines.next_line().await.unwrap().unwrap();
            if line.contains("loadfile") {
                break serde_json::from_str(&line).unwrap();
            }
        };
        assert_eq!(sent["command"]["url"], "/Show - 02.mkv");
        assert_eq!(sent["command"]["options"]["start"], "61.2");
        // The commands after it can fail without the load failing.
        let other = json!({"request_id": 0, "error": "property unavailable"});
        let answer = json!({"request_id": sent["request_id"], "error": "success"});
        write
            .write_all(format!("{other}\n{answer}\n").as_bytes())
            .await
            .unwrap();
        assert_eq!(taken.await, Ok(true));

        // mpv closes before it answers: the sender hears that too.
        let (done, taken) = tokio::sync::oneshot::channel();
        let path = "/Show - 03.mkv".into();
        let load = Load {
            path,
            start: 0.0,
            done,
        };
        load_tx.send(load).await.unwrap();
        while !lines.next_line().await.unwrap().unwrap().contains("03.mkv") {}
        drop((lines, write));
        assert!(taken.await.is_err());
        let _ = served.await.unwrap();
        assert_eq!(events.recv().await, Ok(PlayerEvent::Disconnected));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_load_without_mpv_is_refused_without_waiting_for_the_poll() {
        let name = format!("seiton-test-none-{}", std::process::id());
        let poll = Duration::from_secs(600);
        let (_cfg, cfg_rx) = tokio::sync::watch::channel(WatchConfig { name, poll });
        let (tx, _events) = async_channel::unbounded();
        let (load_tx, loads) = async_channel::unbounded();
        let watcher = tokio::spawn(watch(cfg_rx, loads, tx));
        let (done, taken) = tokio::sync::oneshot::channel();
        let load = Load {
            path: "/a.mkv".into(),
            start: 0.0,
            done,
        };
        load_tx.send(load).await.unwrap();
        let answer = tokio::time::timeout(Duration::from_secs(5), taken).await;
        watcher.abort();
        assert!(answer.expect("refused").is_err());
    }

    struct ResetStream {
        fail_write: bool,
    }

    impl AsyncRead for ResetStream {
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            _buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "reset by peer",
            )))
        }
    }

    impl AsyncWrite for ResetStream {
        fn poll_write(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            if self.fail_write {
                return std::task::Poll::Ready(Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "broken pipe",
                )));
            }
            std::task::Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn disconnected_fires_on_read_error_but_not_before_connected() {
        let (tx, rx) = async_channel::unbounded();
        let err = serve(
            ResetStream { fail_write: false },
            &mut None,
            &async_channel::unbounded().1,
            &tx,
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::ConnectionReset);
        drop(tx);
        let mut got = Vec::new();
        while let Ok(ev) = rx.recv().await {
            got.push(ev);
        }
        assert_eq!(got, vec![PlayerEvent::Connected, PlayerEvent::Disconnected]);

        // Failing before Connected never sends Disconnected.
        let (tx, rx) = async_channel::unbounded();
        let err = serve(
            ResetStream { fail_write: true },
            &mut None,
            &async_channel::unbounded().1,
            &tx,
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::BrokenPipe);
        drop(tx);
        assert!(rx.recv().await.is_err());
    }
}
