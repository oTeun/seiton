//! mpv JSON IPC (DET-01, DET-13): connection manager over a Windows named pipe or a Unix
//! socket, `observe_property` on the properties recognition and the update session need, and a
//! pure fold of mpv's messages into [`PlayerEvent`]s.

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
    events: &async_channel::Sender<PlayerEvent>,
) -> std::io::Result<()> {
    let (read, mut write) = tokio::io::split(stream);
    write.write_all(observe_commands().as_bytes()).await?;
    write.flush().await?;
    let _ = events.send(PlayerEvent::Connected).await;
    let mut state = MpvState::default();
    let mut lines = BufReader::new(read).lines();
    while let Some(line) = lines.next_line().await? {
        for ev in state.apply(&line) {
            if events.send(ev).await.is_err() {
                return Ok(());
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
async fn connect_and_serve(
    path: &str,
    events: &async_channel::Sender<PlayerEvent>,
) -> std::io::Result<()> {
    let pipe = tokio::net::windows::named_pipe::ClientOptions::new().open(path)?;
    serve(pipe, events).await
}

#[cfg(unix)]
async fn connect_and_serve(
    path: &str,
    events: &async_channel::Sender<PlayerEvent>,
) -> std::io::Result<()> {
    let sock = tokio::net::UnixStream::connect(path).await?;
    serve(sock, events).await
}

/// Connect to mpv at `ipc_path(name)` whenever it is running and forward its events; retries
/// every `poll` while no mpv is listening (DET-01). Runs until the receiver is dropped.
pub async fn watch(name: String, poll: Duration, events: async_channel::Sender<PlayerEvent>) {
    let path = ipc_path(&name);
    loop {
        if events.is_closed() {
            return;
        }
        match connect_and_serve(&path, &events).await {
            Ok(()) => {
                let _ = events.send(PlayerEvent::Disconnected).await;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::debug!("mpv ipc: {e}"),
        }
        tokio::time::sleep(poll).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(name: &str, data: Value) -> String {
        json!({"event": "property-change", "id": 1, "name": name, "data": data}).to_string()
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
}
