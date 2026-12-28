//! mpv JSON IPC (DET-01, DET-13): connection manager over a Windows named pipe or a Unix
//! socket, `observe_property` on the properties recognition and the update session need, and a
//! pure fold of mpv's messages into [`PlayerEvent`]s. Opens files in the mpv it is connected to
//! ([`Load`]).

use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

/// Properties observed, with their observe ids.
const OBSERVED: [(u64, &str); 7] = [
    (1, "path"),
    (2, "media-title"),
    (3, "time-pos"),
    (4, "duration"),
    (5, "pause"),
    (6, "idle-active"),
    (7, "eof-reached"),
];

/// Request id of the first [`Load`] of a connection.
const FIRST_LOAD: u64 = 100;

/// How often, and for how long, [`watch`] looks for an mpv Seiton just started
/// ([`PlayerCommand::Launched`]).
const LAUNCH_POLL: Duration = Duration::from_millis(100);
const LAUNCH_WAIT: Duration = Duration::from_secs(15);

/// Commands sent to the connected mpv over JSON IPC.
#[derive(Debug)]
pub enum PlayerCommand {
    /// Open a file (with reply on [`Load::done`]); connects at once if disconnected.
    Load(Load),
    /// Set `pause` directly (never toggle, so a late message cannot flip the state).
    Pause(bool),
    /// Seek to an absolute time in seconds.
    Seek(f64),
    /// Close mpv.
    Quit,
    /// Seiton started an mpv: look for it often for a while, instead of at the next poll.
    Launched,
}

/// JSON line that closes mpv, like closing its window does.
fn quit_command() -> String {
    format!("{}\n", json!({ "command": ["quit"] }))
}

/// JSON line to set mpv's `pause` property directly.
fn pause_command(paused: bool) -> String {
    format!(
        "{}\n",
        json!({ "command": ["set_property", "pause", paused] })
    )
}

/// JSON line for an exact absolute seek to `seconds` (clamped to `>= 0`). Returns `None` for
/// non-finite values.
fn seek_command(seconds: f64) -> Option<String> {
    if !seconds.is_finite() {
        return None;
    }
    let at = seconds.max(0.0);
    Some(format!(
        "{}\n",
        json!({ "command": ["seek", at, "absolute+exact"] })
    ))
}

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
    /// Whether an open file stands at its end: mpv with `keep-open` does not close it there.
    AtEnd(bool),
    /// Nothing is playing any more.
    Stopped(Stop),
    /// The player closed or the connection dropped.
    Disconnected,
}

/// How a file stopped playing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// It played to its end.
    End,
    /// The player was told to quit: its window closed, `q`, or Seiton asked.
    Quit,
    /// Replaced, stopped or failed.
    Other,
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
    pub at_end: bool,
}

impl MpvState {
    /// Fold one JSON line from mpv (events and property changes; command replies ignored).
    pub fn apply(&mut self, line: &str) -> Vec<PlayerEvent> {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        match v.get("event").and_then(Value::as_str) {
            Some("property-change") => {}
            // Comes before the `path` that is gone: the reason is not lost (mpv 0.40).
            Some("end-file") => {
                return self.stop(match v.get("reason").and_then(Value::as_str) {
                    Some("eof") => Stop::End,
                    Some("quit") => Stop::Quit,
                    _ => Stop::Other,
                });
            }
            Some("idle") => return self.stop(Stop::Other),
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
                self.at_end = false;
                match &self.path {
                    Some(_) => vec![self.media_changed()],
                    None => self.stop(Stop::Other),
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
                if self.idle {
                    self.stop(Stop::Other)
                } else {
                    Vec::new()
                }
            }
            "eof-reached" => {
                let at_end = data.as_bool().unwrap_or(false);
                if at_end == self.at_end {
                    return Vec::new();
                }
                self.at_end = at_end;
                vec![PlayerEvent::AtEnd(at_end)]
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

    fn stop(&mut self, how: Stop) -> Vec<PlayerEvent> {
        let was_playing = self.path.is_some() || self.title.is_some();
        self.path = None;
        self.title = None;
        self.time_pos = None;
        self.duration = None;
        self.at_end = false;
        if was_playing {
            vec![PlayerEvent::Stopped(how)]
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
    commands: &async_channel::Receiver<PlayerCommand>,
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
    // An mpv that is closing still says yes to a file, so what comes next waits until it is gone.
    let mut quitting = false;
    let result = loop {
        let mut cmd = first.take().map(PlayerCommand::Load);
        let mut line = Ok(None);
        if cmd.is_none() {
            tokio::select! {
                next = lines.next_line() => line = next,
                Ok(next) = commands.recv(), if !quitting => cmd = Some(next),
            }
        }
        if let Some(cmd) = cmd {
            match cmd {
                PlayerCommand::Load(load) => {
                    request += 1;
                    if let Err(e) = write.write_all(load.commands(request).as_bytes()).await {
                        break Err(e);
                    }
                    waiting.push((request, load.done));
                }
                PlayerCommand::Pause(paused) => {
                    if let Err(e) = write.write_all(pause_command(paused).as_bytes()).await {
                        break Err(e);
                    }
                }
                PlayerCommand::Seek(seconds) => {
                    if let Some(raw) = seek_command(seconds)
                        && let Err(e) = write.write_all(raw.as_bytes()).await
                    {
                        break Err(e);
                    }
                }
                PlayerCommand::Quit => {
                    quitting = true;
                    if let Err(e) = write.write_all(quit_command().as_bytes()).await {
                        break Err(e);
                    }
                }
                PlayerCommand::Launched => {}
            }
            if let Err(e) = write.flush().await {
                break Err(e);
            }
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
    // Before `waiting` is dropped: who hears that starts a new mpv, which gets no pipe of that name
    // on Windows while an end of the old one is open.
    drop((lines, write));
    let _ = events.send(PlayerEvent::Disconnected).await;
    result
}

/// Open a named pipe, waiting a moment while all its instances are taken (`ERROR_PIPE_BUSY`): mpv
/// is making the next one, or it is closing and the name is about to go. Without the wait that
/// reads as "no mpv", and a second one is started.
#[cfg(any(windows, test))]
async fn open_when_free<T>(mut open: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    const PIPE_BUSY: i32 = 231;
    const RETRY: Duration = Duration::from_millis(20);
    for _ in 0..50 {
        match open() {
            Err(e) if e.raw_os_error() == Some(PIPE_BUSY) => tokio::time::sleep(RETRY).await,
            done => return done,
        }
    }
    open()
}

#[cfg(windows)]
async fn connect_and_serve(
    path: &str,
    first: &mut Option<Load>,
    commands: &async_channel::Receiver<PlayerCommand>,
    events: &async_channel::Sender<PlayerEvent>,
) -> std::io::Result<()> {
    let options = tokio::net::windows::named_pipe::ClientOptions::new();
    let pipe = open_when_free(|| options.open(path)).await?;
    serve(pipe, first, commands, events).await
}

#[cfg(unix)]
async fn connect_and_serve(
    path: &str,
    first: &mut Option<Load>,
    commands: &async_channel::Receiver<PlayerCommand>,
    events: &async_channel::Sender<PlayerEvent>,
) -> std::io::Result<()> {
    let sock = tokio::net::UnixStream::connect(path).await?;
    serve(sock, first, commands, events).await
}

/// What is kept of the commands that come in while no mpv is connected: a [`Load`] and when an mpv
/// was started. The rest is meant for an mpv that is gone.
#[derive(Default)]
struct Unconnected {
    load: Option<Load>,
    launched: Option<tokio::time::Instant>,
}

impl Unconnected {
    /// Whether `cmd` is a reason to look for mpv now.
    fn take(&mut self, cmd: PlayerCommand) -> bool {
        match cmd {
            PlayerCommand::Load(load) => self.load = Some(load),
            PlayerCommand::Launched => self.launched = Some(tokio::time::Instant::now()),
            PlayerCommand::Pause(_) | PlayerCommand::Seek(_) | PlayerCommand::Quit => return false,
        }
        true
    }

    /// How long to wait before looking again.
    fn wait(&self, poll: Duration) -> Duration {
        match self.launched {
            Some(at) if at.elapsed() < LAUNCH_WAIT => poll.min(LAUNCH_POLL),
            _ => poll,
        }
    }
}

/// Where and how often [`watch`] looks for mpv: the IPC name (SET-MPV-01) and the poll
/// interval.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchConfig {
    pub name: String,
    pub poll: Duration,
}

/// Connect to mpv at `ipc_path(config.name)` whenever it is running and forward its events;
/// retries every `config.poll` while no mpv is listening (DET-01), and every [`LAUNCH_POLL`] in the
/// first [`LAUNCH_WAIT`] after [`PlayerCommand::Launched`]. Runs until the receiver of `events` is
/// dropped.
///
/// The config is re-read before every connection attempt, and a change ends the wait at once,
/// so editing the IPC name applies without a restart (#239). A connection that
/// is already open stays on the mpv it found until that mpv closes.
///
/// `commands` go to the connected mpv. A [`PlayerCommand::Load`] without one triggers a connect
/// attempt at once (mpv may have just started); when that fails too the load is dropped, and the
/// sender can start an mpv instead. [`PlayerCommand::Pause`], [`PlayerCommand::Seek`] and
/// [`PlayerCommand::Quit`] without a connected mpv are dropped at once and never kept for the next
/// connection.
pub async fn watch(
    mut config: tokio::sync::watch::Receiver<WatchConfig>,
    commands: async_channel::Receiver<PlayerCommand>,
    events: async_channel::Sender<PlayerEvent>,
) {
    let mut kept = Unconnected::default();
    loop {
        if events.is_closed() {
            return;
        }
        while kept.load.is_none()
            && let Ok(cmd) = commands.try_recv()
        {
            kept.take(cmd);
        }
        let WatchConfig { name, poll } = config.borrow_and_update().clone();
        match connect_and_serve(&ipc_path(&name), &mut kept.load, &commands, &events).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::debug!("mpv ipc: {e}"),
        }
        // Not taken: no mpv is listening.
        kept.load = None;
        let poll = kept.wait(poll);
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
        tokio::pin!(wait);
        loop {
            tokio::select! {
                () = &mut wait => break,
                next = commands.recv() => match next {
                    Ok(cmd) => {
                        if kept.take(cmd) {
                            break;
                        }
                    }
                    Err(_) => {
                        (&mut wait).await;
                        break;
                    }
                },
            }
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
            vec![PlayerEvent::Stopped(Stop::End)]
        );
        assert!(s.apply(r#"{"event":"end-file"}"#).is_empty(), "stops once");
    }

    /// The messages of a real mpv 0.40: only a file that ran out has ended.
    #[test]
    fn tells_the_end_of_a_file_from_closing_it() {
        for (reason, how) in [
            ("quit", Stop::Quit),
            ("stop", Stop::Other),
            ("error", Stop::Other),
            ("redirect", Stop::Other),
        ] {
            let mut s = MpvState::default();
            s.apply(&change("path", json!("/1.mkv")));
            let end = json!({"event": "end-file", "reason": reason}).to_string();
            assert_eq!(s.apply(&end), vec![PlayerEvent::Stopped(how)]);
        }
        // `keep-open`: the file stays, and seeking back takes it from its end.
        let mut s = MpvState::default();
        s.apply(&change("path", json!("/1.mkv")));
        assert!(s.apply(&change("eof-reached", json!(false))).is_empty());
        assert_eq!(
            s.apply(&change("eof-reached", json!(true))),
            vec![PlayerEvent::AtEnd(true)]
        );
        assert_eq!(
            s.apply(&change("eof-reached", json!(false))),
            vec![PlayerEvent::AtEnd(false)]
        );
        s.apply(&change("eof-reached", json!(true)));
        assert_eq!(
            s.apply(r#"{"event":"end-file","reason":"quit"}"#),
            vec![PlayerEvent::Stopped(Stop::Quit)]
        );
        assert!(s.apply(&change("path", Value::Null)).is_empty());
        assert!(s.apply(&change("eof-reached", Value::Null)).is_empty());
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
            vec![PlayerEvent::Stopped(Stop::Other)]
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
        assert_eq!(observe_commands().lines().count(), 7);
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
        load_tx.send(PlayerCommand::Load(load)).await.unwrap();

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
        load_tx.send(PlayerCommand::Load(load)).await.unwrap();
        while !lines.next_line().await.unwrap().unwrap().contains("03.mkv") {}
        drop((lines, write));
        assert!(taken.await.is_err());
        let _ = served.await.unwrap();
        assert_eq!(events.recv().await, Ok(PlayerEvent::Disconnected));
    }

    #[test]
    fn command_json_for_load_pause_and_seek() {
        let (done, _taken) = tokio::sync::oneshot::channel();
        let load = Load {
            path: "/Show - 04.mkv".into(),
            start: 90.25,
            done,
        };
        let load_lines: Vec<Value> = load
            .commands(101)
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(load_lines.len(), 3);
        assert_eq!(load_lines[0]["command"]["name"], "loadfile");
        assert_eq!(load_lines[0]["command"]["url"], "/Show - 04.mkv");
        assert_eq!(load_lines[0]["command"]["flags"], "replace");
        assert_eq!(load_lines[0]["command"]["options"]["start"], "90.2");
        assert_eq!(load_lines[0]["request_id"], 101);
        assert_eq!(
            load_lines[1]["command"],
            json!(["set_property", "pause", false])
        );
        assert_eq!(
            load_lines[2]["command"],
            json!(["set_property", "window-minimized", false])
        );

        let pause_on: Value = serde_json::from_str(&pause_command(true)).unwrap();
        assert_eq!(
            pause_on,
            json!({ "command": ["set_property", "pause", true] })
        );
        let pause_off: Value = serde_json::from_str(&pause_command(false)).unwrap();
        assert_eq!(
            pause_off,
            json!({ "command": ["set_property", "pause", false] })
        );

        let seek: Value = serde_json::from_str(&seek_command(123.5).unwrap()).unwrap();
        assert_eq!(
            seek,
            json!({ "command": ["seek", 123.5, "absolute+exact"] })
        );
        let clamped: Value = serde_json::from_str(&seek_command(-10.0).unwrap()).unwrap();
        assert_eq!(
            clamped,
            json!({ "command": ["seek", 0.0, "absolute+exact"] })
        );
        assert!(seek_command(f64::NAN).is_none());
        assert!(seek_command(f64::INFINITY).is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn pause_and_seek_are_sent_to_the_connected_mpv() {
        let (ours, mpv) = tokio::io::duplex(4096);
        let (tx, events) = async_channel::unbounded();
        let (cmd_tx, cmds) = async_channel::unbounded();
        let served = tokio::spawn(async move { serve(ours, &mut None, &cmds, &tx).await });
        assert_eq!(events.recv().await, Ok(PlayerEvent::Connected));

        cmd_tx.send(PlayerCommand::Pause(true)).await.unwrap();
        cmd_tx.send(PlayerCommand::Seek(42.5)).await.unwrap();
        cmd_tx.send(PlayerCommand::Pause(false)).await.unwrap();

        let (read, _write) = tokio::io::split(mpv);
        let mut lines = BufReader::new(read).lines();
        // Skip the 6 observe_property lines.
        for _ in 0..OBSERVED.len() {
            lines.next_line().await.unwrap().unwrap();
        }
        let first: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        let second: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        let third: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(first["command"], json!(["set_property", "pause", true]));
        assert_eq!(second["command"], json!(["seek", 42.5, "absolute+exact"]));
        assert_eq!(third["command"], json!(["set_property", "pause", false]));

        drop((lines, _write));
        let _ = served.await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "current_thread")]
    async fn pause_without_a_connection_does_nothing_later() {
        let id = std::process::id();
        let name = format!("seiton-test-pause-drop-{id}");
        let sock_path = ipc_path(&name);
        let _ = std::fs::remove_file(&sock_path);
        let (cfg, cfg_rx) = tokio::sync::watch::channel(WatchConfig {
            name: name.clone(),
            poll: Duration::from_secs(600),
        });
        let (tx, events) = async_channel::unbounded();
        let (cmd_tx, cmds) = async_channel::unbounded();
        let watcher = tokio::spawn(watch(cfg_rx, cmds, tx));
        // Let the watcher miss once and enter its wait loop.
        tokio::time::sleep(Duration::from_millis(50)).await;

        // Sent while disconnected: must be dropped at once and never delivered later.
        cmd_tx.send(PlayerCommand::Pause(true)).await.unwrap();
        cmd_tx.send(PlayerCommand::Seek(30.0)).await.unwrap();
        cmd_tx.send(PlayerCommand::Quit).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;

        // Now an mpv starts listening and the watcher connects.
        let listener = tokio::net::UnixListener::bind(&sock_path).expect("bind test socket");
        cfg.send_replace(WatchConfig {
            name,
            poll: Duration::from_secs(600),
        });
        let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .expect("accepted")
            .unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), events.recv())
                .await
                .unwrap(),
            Ok(PlayerEvent::Connected)
        );

        let (read, _write) = tokio::io::split(stream);
        let mut lines = BufReader::new(read).lines();
        // Only the 6 observe_property lines should arrive, no buffered pause/seek/quit.
        for _ in 0..OBSERVED.len() {
            let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert!(line.contains("observe_property"), "unexpected line: {line}");
        }
        let extra = tokio::time::timeout(Duration::from_millis(150), lines.next_line()).await;
        watcher.abort();
        let _ = std::fs::remove_file(&sock_path);
        assert!(extra.is_err(), "stale command was sent after connecting");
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
        load_tx.send(PlayerCommand::Load(load)).await.unwrap();
        let answer = tokio::time::timeout(Duration::from_secs(5), taken).await;
        watcher.abort();
        assert!(answer.expect("refused").is_err());
    }

    /// Opening an episode without an mpv: the look for one fails before the new mpv listens, and it
    /// is found soon after that, not at the next poll.
    #[cfg(unix)]
    #[tokio::test(flavor = "current_thread")]
    async fn a_started_mpv_is_found_without_waiting_for_the_poll() {
        let name = format!("seiton-test-launched-{}", std::process::id());
        let sock_path = ipc_path(&name);
        let _ = std::fs::remove_file(&sock_path);
        let poll = Duration::from_secs(600);
        let (_cfg, cfg_rx) = tokio::sync::watch::channel(WatchConfig { name, poll });
        let (tx, events) = async_channel::unbounded();
        let (cmd_tx, cmds) = async_channel::unbounded();
        let watcher = tokio::spawn(watch(cfg_rx, cmds, tx));
        // Twice: right after an mpv closed it is the same.
        for _ in 0..2 {
            let (done, taken) = tokio::sync::oneshot::channel();
            let load = Load {
                path: "/a.mkv".into(),
                start: 0.0,
                done,
            };
            cmd_tx.send(PlayerCommand::Load(load)).await.unwrap();
            assert!(taken.await.is_err(), "no mpv to take it");
            cmd_tx.send(PlayerCommand::Launched).await.unwrap();
            // mpv needs a moment before it listens.
            tokio::time::sleep(Duration::from_millis(250)).await;
            let listener = tokio::net::UnixListener::bind(&sock_path).expect("bind test socket");
            let listening = std::time::Instant::now();
            let event = tokio::time::timeout(Duration::from_secs(5), events.recv()).await;
            assert_eq!(event.expect("found"), Ok(PlayerEvent::Connected));
            assert!(listening.elapsed() < Duration::from_secs(2));
            // It closes.
            drop(listener);
            let _ = std::fs::remove_file(&sock_path);
            assert_eq!(events.recv().await, Ok(PlayerEvent::Disconnected));
        }
        watcher.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn looking_often_ends() {
        let poll = Duration::from_secs(3);
        let mut kept = Unconnected::default();
        assert_eq!(kept.wait(poll), poll);
        assert!(kept.take(PlayerCommand::Launched));
        assert_eq!(kept.wait(poll), LAUNCH_POLL);
        tokio::time::advance(LAUNCH_WAIT).await;
        assert_eq!(kept.wait(poll), poll);
        // Meant for an mpv that is gone.
        assert!(!kept.take(PlayerCommand::Quit));
    }

    /// An mpv that is closing still takes a file and then never plays it: the next one waits until
    /// it is gone, so that it opens in a new mpv.
    #[tokio::test(flavor = "current_thread")]
    async fn nothing_is_opened_in_an_mpv_that_is_told_to_quit() {
        let (ours, mpv) = tokio::io::duplex(4096);
        let (tx, events) = async_channel::unbounded();
        let (cmd_tx, cmds) = async_channel::unbounded();
        let left = cmds.clone();
        let served = tokio::spawn(async move { serve(ours, &mut None, &cmds, &tx).await });
        assert_eq!(events.recv().await, Ok(PlayerEvent::Connected));
        cmd_tx.send(PlayerCommand::Quit).await.unwrap();
        let (done, _taken) = tokio::sync::oneshot::channel();
        let load = Load {
            path: "/b.mkv".into(),
            start: 0.0,
            done,
        };
        cmd_tx.send(PlayerCommand::Load(load)).await.unwrap();

        let (read, write) = tokio::io::split(mpv);
        let mut lines = BufReader::new(read).lines();
        for _ in 0..OBSERVED.len() {
            lines.next_line().await.unwrap().unwrap();
        }
        let sent: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(sent, json!({ "command": ["quit"] }));
        let more = tokio::time::timeout(Duration::from_millis(50), lines.next_line()).await;
        assert!(more.is_err(), "sent to an mpv that is closing: {more:?}");
        drop((lines, write));
        served.await.unwrap().unwrap();
        assert_eq!(events.recv().await, Ok(PlayerEvent::Disconnected));
        assert!(matches!(left.try_recv(), Ok(PlayerCommand::Load(_))));
    }

    #[tokio::test(start_paused = true)]
    async fn a_busy_pipe_is_tried_again_until_it_is_free_or_gone() {
        let error = std::io::Error::from_raw_os_error;
        let mut tries = 0;
        let opened = open_when_free(|| {
            tries += 1;
            if tries < 4 {
                Err(error(231))
            } else {
                Ok(tries)
            }
        });
        assert_eq!(opened.await.unwrap(), 4);
        // Gone (ERROR_FILE_NOT_FOUND): nothing to wait for.
        let gone = open_when_free(|| Err::<(), _>(error(2))).await;
        assert_eq!(gone.unwrap_err().raw_os_error(), Some(2));
        // Busy for good: it does not wait for ever.
        let busy = open_when_free(|| Err::<(), _>(error(231))).await;
        assert_eq!(busy.unwrap_err().raw_os_error(), Some(231));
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
