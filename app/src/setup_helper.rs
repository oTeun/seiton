//! The setup helper (#291): one dialog that checks the two programs Seiton works with, mpv
//! for playback and qBittorrent for downloads. It says what is missing or why Seiton does not
//! see them, and fixes what it can: points Settings at an installed copy, adds or corrects
//! `input-ipc-server` in `mpv.conf`, turns on qBittorrent's Web UI, starts qBittorrent.
//!
//! Opened from Settings > Playback, Settings > Torrents > Clients, the command palette, the
//! toast when mpv does not start and the Torrents page's Downloads popover when the client
//! does not answer.
//!
//! What is on disk is gathered off the UI thread ([`gather_mpv`], [`gather_qbt`]); turning
//! those facts into the rows of the dialog is pure ([`mpv_checks`], [`qbt_checks`]).

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, ClipboardItem, Context, ElementId, InteractiveElement as _,
    IntoElement as _, ParentElement as _, PathPromptOptions, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use seiton_platform::programs::{self, Program};
use seiton_torrent::ClientKind;
use seiton_torrent::clients::ClientError;
use seiton_torrent::qbit_config::{self, WebUiConfig};
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::dialog::{dialog_card, dialog_title};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use crate::shell::Shell;

/// Which program the helper was opened for; its section comes first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Mpv,
    QBittorrent,
}

/// What Seiton found about mpv on this computer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MpvFacts {
    /// Settings > Playback > mpv executable.
    pub configured: Option<PathBuf>,
    pub configured_exists: bool,
    /// The `mpv` that `PATH` finds.
    pub on_path: Option<PathBuf>,
    /// Every installed copy found, `on_path` included.
    pub found: Vec<PathBuf>,
    /// `--version` of the copy Seiton starts: its first line, or why it did not start.
    pub version: Option<Result<String, String>>,
    pub conf_path: Option<PathBuf>,
    /// The `input-ipc-server` value in `mpv.conf`.
    pub conf_ipc: Option<String>,
    /// Where Seiton connects ([`seiton_player::ipc_path`]).
    pub expected_ipc: String,
    pub install_command: Option<String>,
}

/// What Seiton found about qBittorrent on this computer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QbtFacts {
    /// Settings > Torrents > qBittorrent executable.
    pub configured: Option<PathBuf>,
    pub configured_exists: bool,
    pub found: Vec<PathBuf>,
    /// `None`: Seiton cannot tell on this system.
    pub running: Option<bool>,
    pub config_path: Option<PathBuf>,
    pub webui: Option<WebUiConfig>,
    pub install_command: Option<String>,
}

impl QbtFacts {
    /// The executable Seiton would start.
    fn exe(&self) -> Option<&PathBuf> {
        self.configured
            .as_ref()
            .filter(|_| self.configured_exists)
            .or_else(|| self.found.first())
    }
}

/// Settings and live state the checks read (on the UI thread, at render).
#[derive(Clone, Debug)]
pub struct Live {
    pub detection_enabled: bool,
    pub mpv_connected: bool,
    pub client: ClientKind,
    pub qbt_host: String,
    pub qbt_port: u16,
    pub qbt_has_login: bool,
    /// The connection test; `None` while it runs.
    pub qbt_test: Option<Result<String, ClientError>>,
}

/// Gather the mpv facts. Blocking (file system, runs `mpv --version`).
pub fn gather_mpv(configured: Option<PathBuf>, ipc_name: &str) -> MpvFacts {
    let configured = configured.filter(|p| !p.as_os_str().is_empty());
    let configured_exists = configured.as_ref().is_some_and(|p| p.is_file());
    let on_path = programs::find_on_path(Program::Mpv.exe_name());
    let found = programs::find(Program::Mpv);
    let start = if configured.is_some() {
        configured.clone().filter(|_| configured_exists)
    } else {
        on_path.clone()
    };
    let version =
        start.map(|exe| programs::version(&exe, Duration::from_secs(5)).map_err(|e| e.to_string()));
    let conf_path = seiton_player::launch::config_path(configured.as_deref());
    let conf_ipc = conf_path
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| seiton_player::launch::ipc_server_value(&t));
    MpvFacts {
        configured,
        configured_exists,
        on_path,
        found,
        version,
        conf_path,
        conf_ipc,
        expected_ipc: seiton_player::ipc_path(ipc_name),
        install_command: programs::install_command(Program::Mpv),
    }
}

/// Gather the qBittorrent facts. Blocking (file system, process list).
pub fn gather_qbt(configured: &str) -> QbtFacts {
    let configured = Some(PathBuf::from(configured.trim())).filter(|p| !p.as_os_str().is_empty());
    let configured_exists = configured.as_ref().is_some_and(|p| p.is_file());
    let found = programs::find(Program::QBittorrent);
    let exe = configured
        .as_ref()
        .filter(|_| configured_exists)
        .or(found.first());
    let config_path = qbit_config::config_path(exe.map(PathBuf::as_path));
    let webui = config_path
        .as_ref()
        .and_then(|p| qbit_config::read_webui(p).ok());
    QbtFacts {
        configured,
        configured_exists,
        found,
        running: programs::is_running(Program::QBittorrent),
        config_path,
        webui,
        install_command: programs::install_command(Program::QBittorrent),
    }
}

/// How a check came out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Ok,
    /// Not needed for Seiton to work, but worth doing.
    Optional,
    Checking,
    Problem,
}

/// A button on a check row.
#[derive(Clone, Debug, PartialEq)]
pub enum Fix {
    OpenUrl(&'static str),
    Copy(String),
    UseMpv(PathBuf),
    /// Empty the mpv path so `mpv` from `PATH` is used.
    ClearMpvPath,
    BrowseMpv,
    TurnOnDetection,
    AddIpcToConf,
    RepointMpvConf,
    UseQbittorrent,
    UseQbt(PathBuf),
    BrowseQbt,
    StartQbt(PathBuf),
    EnableWebUi,
    UseQbtPort(u16),
    SkipLocalLogin,
    OpenClientSettings,
}

/// One row of the dialog.
#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub status: Status,
    pub title: String,
    pub detail: String,
    pub fixes: Vec<(String, Fix)>,
}

impl Check {
    fn new(status: Status, title: impl Into<String>, detail: impl Into<String>) -> Self {
        Check {
            status,
            title: title.into(),
            detail: detail.into(),
            fixes: Vec::new(),
        }
    }

    fn fix(mut self, label: impl Into<String>, fix: Fix) -> Self {
        self.fixes.push((label.into(), fix));
        self
    }

    fn fix_if(self, cond: bool, label: impl Into<String>, fix: Fix) -> Self {
        if cond { self.fix(label, fix) } else { self }
    }
}

/// The worst status of `checks`.
#[cfg(test)]
fn overall(checks: &[Check]) -> Status {
    checks.iter().map(|c| c.status).max().unwrap_or(Status::Ok)
}

fn shown(p: &Path) -> String {
    p.display().to_string()
}

/// Pure: the mpv rows.
pub fn mpv_checks(facts: Option<&MpvFacts>, live: &Live) -> Vec<Check> {
    let mut out = Vec::new();
    match facts {
        None => out.push(Check::new(Status::Checking, "Looking for mpv...", "")),
        Some(f) => out.push(mpv_install_check(f)),
    }

    out.push(if !live.detection_enabled {
        Check::new(
            Status::Problem,
            "Detection is off",
            "Media detection is off, so what you watch does not update your list.",
        )
        .fix("Turn on", Fix::TurnOnDetection)
    } else if live.mpv_connected {
        Check::new(
            Status::Ok,
            "Seiton sees mpv",
            "Connected to the mpv playing now.",
        )
    } else {
        Check::new(
            Status::Ok,
            "Seiton watches mpv",
            "Episodes you play from Seiton are always seen.",
        )
    });

    if let Some(f) = facts {
        out.push(match (&f.conf_path, &f.conf_ipc) {
            (None, _) => Check::new(
                Status::Optional,
                "mpv you open yourself",
                "Seiton could not find mpv's settings folder, so it cannot see mpv opened \
                 outside Seiton.",
            ),
            (Some(conf), None) => Check::new(
                Status::Optional,
                "mpv you open yourself is not detected",
                format!(
                    "To also see mpv opened from your file manager, Seiton can add one line to \
                     {}.",
                    shown(conf)
                ),
            )
            .fix("Detect mpv I open myself", Fix::AddIpcToConf),
            (Some(conf), Some(v)) if seiton_player::launch::ipc_matches(v, &f.expected_ipc) => {
                Check::new(
                    Status::Ok,
                    "mpv you open yourself is seen too",
                    format!("{} has Seiton's input-ipc-server line.", shown(conf)),
                )
            }
            (Some(conf), Some(v)) => Check::new(
                Status::Problem,
                "Not detected when opened outside Seiton",
                format!(
                    "{} makes mpv listen on {v}, but Seiton connects to {}. mpv you open \
                     yourself is not seen.",
                    shown(conf),
                    f.expected_ipc
                ),
            )
            .fix("Fix mpv.conf", Fix::RepointMpvConf),
        });
    }
    out
}

fn mpv_install_check(f: &MpvFacts) -> Check {
    let other = |not: Option<&PathBuf>| f.found.iter().find(|p| Some(*p) != not).cloned();
    if let Some(p) = f.configured.as_ref().filter(|_| !f.configured_exists) {
        let c = Check::new(
            Status::Problem,
            "Not found where Settings says",
            format!(
                "Settings > Playback points to {}, which does not exist.",
                shown(p)
            ),
        );
        return match other(Some(p)) {
            Some(q) if Some(&q) == f.on_path.as_ref() => c
                .fix("Use mpv from PATH", Fix::ClearMpvPath)
                .fix("Browse...", Fix::BrowseMpv),
            Some(q) => c
                .fix(format!("Use {}", shown(&q)), Fix::UseMpv(q))
                .fix("Browse...", Fix::BrowseMpv),
            None => c
                .fix("Browse...", Fix::BrowseMpv)
                .fix("Download mpv", Fix::OpenUrl(Program::Mpv.download_url())),
        };
    }
    let exe = f.configured.as_ref().or(f.on_path.as_ref());
    match (exe, &f.version) {
        (Some(exe), Some(Err(e))) => Check::new(
            Status::Problem,
            "Does not start",
            format!("{}: {e}", shown(exe)),
        )
        .fix("Browse...", Fix::BrowseMpv)
        .fix("Download mpv", Fix::OpenUrl(Program::Mpv.download_url())),
        (Some(exe), Some(Ok(v))) => {
            let version = v
                .strip_prefix("mpv ")
                .and_then(|r| r.split_whitespace().next())
                .map(|v| format!("mpv {v} at "))
                .unwrap_or_default();
            Check::new(
                Status::Ok,
                "mpv is installed",
                format!("{version}{}", shown(exe)),
            )
        }
        (Some(exe), None) => Check::new(Status::Ok, "mpv is installed", shown(exe)),
        (None, _) => match f.found.first() {
            Some(p) => Check::new(
                Status::Problem,
                "Installed, but Seiton cannot find it",
                format!(
                    "mpv is installed at {}, but not on PATH, so Seiton needs to know where \
                     it is.",
                    shown(p)
                ),
            )
            .fix("Use this mpv", Fix::UseMpv(p.clone()))
            .fix("Browse...", Fix::BrowseMpv),
            None => {
                let how = if cfg!(windows) {
                    "Seiton plays episodes with mpv. mpv for Windows comes as an archive: \
                     unzip it into a folder that stays (such as C:\\Programs\\mpv), then press \
                     Browse and pick mpv.exe."
                } else {
                    "Seiton plays episodes with mpv. Install it with your package manager, \
                     then press Check again."
                };
                let detail = match &f.install_command {
                    Some(cmd) => format!("{how} To install it from a terminal: {cmd}"),
                    None => how.to_string(),
                };
                Check::new(Status::Problem, "Not installed", detail)
                    .fix("Download mpv", Fix::OpenUrl(Program::Mpv.download_url()))
                    .fix_if(
                        f.install_command.is_some(),
                        "Copy command",
                        Fix::Copy(f.install_command.clone().unwrap_or_default()),
                    )
                    .fix("Browse...", Fix::BrowseMpv)
            }
        },
    }
}

/// Whether `host` (as typed in Settings) is this computer.
pub fn is_local_host(host: &str) -> bool {
    let h = host
        .trim()
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_end_matches('/');
    let h = h
        .strip_prefix('[')
        .and_then(|r| r.split_once(']'))
        .map_or_else(|| h.split(':').next().unwrap_or(h), |(inner, _)| inner);
    matches!(
        h.to_ascii_lowercase().as_str(),
        "" | "127.0.0.1" | "localhost" | "::1" | "0.0.0.0"
    )
}

/// Pure: the qBittorrent rows.
pub fn qbt_checks(facts: Option<&QbtFacts>, live: &Live) -> Vec<Check> {
    if live.client != ClientKind::QBittorrent {
        return vec![
            Check::new(
                Status::Optional,
                format!("Seiton uses {}", live.client.label()),
                "qBittorrent is recommended: Seiton adds torrents straight into each anime's \
                 folder.",
            )
            .fix("Use qBittorrent", Fix::UseQbittorrent),
        ];
    }
    let local = is_local_host(&live.qbt_host);
    let address = format!("{}:{}", live.qbt_host, live.qbt_port);
    let connected = matches!(live.qbt_test, Some(Ok(_)));
    let mut out = Vec::new();
    let Some(f) = facts.filter(|_| local) else {
        if local {
            out.push(Check::new(
                Status::Checking,
                "Looking for qBittorrent...",
                "",
            ));
        }
        out.push(connection_check(None, live, &address, local));
        return out;
    };
    let exe = f.exe().cloned();

    // Installed?
    if let Some(p) = f.configured.as_ref().filter(|_| !f.configured_exists) {
        out.push(
            match f.found.first() {
                Some(q) => Check::new(
                    Status::Problem,
                    "Not found where Settings says",
                    format!(
                        "Settings > Torrents points to {}, which does not exist. qBittorrent \
                         is installed at {}.",
                        shown(p),
                        shown(q)
                    ),
                )
                .fix("Use this one", Fix::UseQbt(q.clone())),
                None => Check::new(
                    Status::Problem,
                    "Not found where Settings says",
                    format!(
                        "Settings > Torrents points to {}, which does not exist.",
                        shown(p)
                    ),
                ),
            }
            .fix("Browse...", Fix::BrowseQbt),
        );
    } else if let Some(p) = &exe {
        out.push(if f.configured.is_some() {
            Check::new(Status::Ok, "qBittorrent is installed", shown(p))
        } else {
            Check::new(
                Status::Optional,
                "qBittorrent is installed",
                format!(
                    "{}. Seiton can start it for downloads when it is closed, once it knows \
                     where it is.",
                    shown(p)
                ),
            )
            .fix("Let Seiton start it", Fix::UseQbt(p.clone()))
        });
    } else if f.running == Some(true) || connected {
        out.push(
            Check::new(
                Status::Optional,
                "qBittorrent is installed",
                "Seiton does not know where, so it cannot start qBittorrent when it is closed.",
            )
            .fix("Browse...", Fix::BrowseQbt),
        );
    } else {
        let how = "Seiton sends torrents to qBittorrent, which downloads them into each \
                   anime's folder. Install it, then press Check again.";
        let detail = match &f.install_command {
            Some(cmd) => format!("{how} To install it from a terminal: {cmd}"),
            None => how.to_string(),
        };
        out.push(
            Check::new(Status::Problem, "Not installed", detail)
                .fix(
                    "Download qBittorrent",
                    Fix::OpenUrl(Program::QBittorrent.download_url()),
                )
                .fix_if(
                    f.install_command.is_some(),
                    "Copy command",
                    Fix::Copy(f.install_command.clone().unwrap_or_default()),
                )
                .fix("Browse...", Fix::BrowseQbt),
        );
        return out;
    }

    // qBittorrent's own Web UI settings.
    let close_first = if f.running == Some(true) {
        " Close qBittorrent first (File > Exit), because it saves its settings when it quits."
    } else {
        ""
    };
    match &f.webui {
        None if !connected => out.push(
            Check::new(
                Status::Problem,
                "Never started yet",
                "Start qBittorrent once so it creates its settings, then press Check again.",
            )
            .fix_if(
                exe.is_some() && f.running != Some(true),
                "Start qBittorrent",
                Fix::StartQbt(exe.clone().unwrap_or_default()),
            ),
        ),
        None => {}
        Some(w) if !w.is_enabled() => out.push(
            Check::new(
                Status::Problem,
                "Web UI is off",
                format!(
                    "Seiton talks to qBittorrent through its Web UI. Seiton can turn it on for \
                     this computer only, without a login.{close_first} You can also turn it on \
                     in qBittorrent: Tools > Options > Web UI."
                ),
            )
            .fix("Turn on Web UI", Fix::EnableWebUi),
        ),
        Some(w) if w.port() != live.qbt_port => out.push(
            Check::new(
                Status::Problem,
                "Port does not match",
                format!(
                    "qBittorrent's Web UI is on port {}, but Seiton connects to port {}.",
                    w.port(),
                    live.qbt_port
                ),
            )
            .fix(format!("Use port {}", w.port()), Fix::UseQbtPort(w.port())),
        ),
        Some(w) if w.asks_local_login() && !live.qbt_has_login && !connected => out.push(
            Check::new(
                Status::Problem,
                "Asks for a login",
                format!(
                    "Seiton has no qBittorrent login. qBittorrent can skip the login for \
                     programs on this computer, or you can enter the Web UI username and \
                     password in Settings.{close_first}"
                ),
            )
            .fix("Skip login", Fix::SkipLocalLogin)
            .fix("Enter login", Fix::OpenClientSettings),
        ),
        Some(w) => out.push(Check::new(
            Status::Ok,
            "qBittorrent's Web UI is on",
            if w.asks_local_login() {
                format!("Port {}.", w.port())
            } else {
                format!("Port {}, no login needed on this computer.", w.port())
            },
        )),
    }

    let start = exe.filter(|_| f.running != Some(true));
    out.push(connection_check(Some((f, start)), live, &address, local));
    out
}

fn connection_check(
    facts: Option<(&QbtFacts, Option<PathBuf>)>,
    live: &Live,
    address: &str,
    local: bool,
) -> Check {
    let (running, start) = match facts {
        Some((f, s)) => (f.running, s),
        None => (None, None),
    };
    match &live.qbt_test {
        None => Check::new(
            Status::Checking,
            "Connecting to qBittorrent...",
            address.to_string(),
        ),
        Some(Ok(v)) => Check::new(
            Status::Ok,
            "Seiton is connected",
            format!("qBittorrent {v} at {address}."),
        ),
        Some(Err(ClientError::Unreachable(_))) => {
            let detail = if !local {
                format!(
                    "Nothing answers at {address}. Check that qBittorrent runs there with its \
                     Web UI on."
                )
            } else if running == Some(false) {
                "qBittorrent is closed.".to_string()
            } else if running == Some(true) {
                format!(
                    "qBittorrent is running but does not answer at {address}. Check its Web UI \
                     above."
                )
            } else {
                format!("Nothing answers at {address}. Is qBittorrent running?")
            };
            Check::new(Status::Problem, "Not reachable", detail)
                .fix_if(
                    start.is_some(),
                    "Start qBittorrent",
                    Fix::StartQbt(start.clone().unwrap_or_default()),
                )
                .fix_if(!local, "Open settings", Fix::OpenClientSettings)
        }
        Some(Err(ClientError::Auth)) => Check::new(
            Status::Problem,
            "Login rejected",
            "Check the Web UI username and password in Settings > Torrents > Clients.",
        )
        .fix("Enter login", Fix::OpenClientSettings)
        .fix_if(local, "Skip login", Fix::SkipLocalLogin),
        Some(Err(e)) => Check::new(Status::Problem, "Answered with an error", e.to_string())
            .fix("Open settings", Fix::OpenClientSettings),
    }
}

/// What the dialog shows for one program: the most important row, in a few words.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub status: Status,
    pub text: String,
    /// The longer explanation, shown as a tooltip.
    pub detail: String,
    /// At most two buttons.
    pub fixes: Vec<(String, Fix)>,
}

/// Pure: the first problem, else "Checking...", else "Ready" (with the first optional fix).
pub fn summary(checks: &[Check]) -> Summary {
    let pick = checks
        .iter()
        .find(|c| c.status == Status::Problem)
        .or_else(|| checks.iter().find(|c| c.status == Status::Checking));
    match pick {
        Some(c) => Summary {
            status: c.status,
            text: if c.status == Status::Checking {
                "Checking...".into()
            } else {
                c.title.clone()
            },
            detail: c.detail.clone(),
            fixes: c.fixes.iter().take(2).cloned().collect(),
        },
        None => {
            let extra = checks
                .iter()
                .find(|c| c.status == Status::Optional && !c.fixes.is_empty());
            Summary {
                status: Status::Ok,
                text: "Ready".into(),
                detail: extra.map(|c| c.detail.clone()).unwrap_or_default(),
                fixes: extra.map(|c| c.fixes[..1].to_vec()).unwrap_or_default(),
            }
        }
    }
}

/// The dialog's state, kept by the [`Shell`].
#[derive(Default)]
pub struct SetupHelper {
    pub open: bool,
    pub focus: Tool,
    pub mpv: Option<MpvFacts>,
    pub qbt: Option<QbtFacts>,
    pub qbt_test: Option<Result<String, ClientError>>,
    /// The result of the last button, and whether it failed.
    pub message: Option<(String, bool)>,
    /// Bumped by every check; older results are dropped.
    generation: u64,
}

/// qBittorrent gets this long to open its Web UI after Seiton starts it.
const START_WAIT: Duration = Duration::from_secs(4);

impl Shell {
    /// Open the helper with `focus` first, and check everything.
    pub(crate) fn open_setup_helper(&mut self, focus: Tool, cx: &mut Context<Self>) {
        let h = &mut self.setup;
        h.open = true;
        h.focus = focus;
        h.message = None;
        self.recheck_setup(cx);
    }

    /// Esc: close the helper when open.
    pub(crate) fn close_setup_helper(&mut self) -> bool {
        std::mem::take(&mut self.setup.open)
    }

    /// Gather the facts again and test the connection.
    pub(crate) fn recheck_setup(&mut self, cx: &mut Context<Self>) {
        self.setup.generation += 1;
        let generation = self.setup.generation;
        let (mpv_path, ipc_name, client, qbt_path) = {
            let s = self.state.read(cx);
            (
                s.settings.mpv.path.clone(),
                s.settings.mpv.ipc_name.clone(),
                s.torrent.settings.download.client,
                s.torrent.settings.clients.qbittorrent.path.clone(),
            )
        };
        let h = &mut self.setup;
        h.mpv = None;
        h.qbt = None;
        h.qbt_test = None;
        let gather =
            cx.background_spawn(
                async move { (gather_mpv(mpv_path, &ipc_name), gather_qbt(&qbt_path)) },
            );
        cx.spawn(async move |this, cx| {
            let (mpv, mut qbt) = gather.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.setup.generation != generation {
                    return;
                }
                // Found but not in Settings: remember it, so Seiton can start qBittorrent.
                if qbt.configured.is_none()
                    && let Some(exe) = qbt.found.first().cloned()
                {
                    let path = exe.display().to_string();
                    this.state.update(cx, |s, _| {
                        s.update_torrent_settings(|t| t.clients.qbittorrent.path = path)
                    });
                    this.sync_setup_fields(window, cx);
                    qbt.configured = Some(exe);
                    qbt.configured_exists = true;
                }
                this.setup.mpv = Some(mpv);
                this.setup.qbt = Some(qbt);
                cx.notify();
            });
        })
        .detach();
        if client == ClientKind::QBittorrent {
            let svc = self.state.read(cx).services.torrents.clone();
            let test = gpui_tokio::Tokio::spawn(cx, async move {
                svc.check_client(ClientKind::QBittorrent).await
            });
            cx.spawn(async move |this, cx| {
                let r = match test.await {
                    Ok(r) => r,
                    Err(e) => Err(ClientError::Other(e.to_string())),
                };
                let _ = this.update(cx, |this, cx| {
                    if this.setup.generation == generation {
                        this.setup.qbt_test = Some(r);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Check again after qBittorrent had time to start.
    fn recheck_setup_later(&mut self, cx: &mut Context<Self>) {
        let timer = cx.background_executor().timer(START_WAIT);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                if this.setup.open {
                    this.recheck_setup(cx);
                }
            });
        })
        .detach();
    }

    fn setup_message(&mut self, text: impl Into<String>, error: bool, cx: &mut Context<Self>) {
        self.setup.message = Some((text.into(), error));
        cx.notify();
    }

    /// Put the current settings back into the Settings fields after the helper changed them.
    fn sync_setup_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_setup_settings(window, cx);
    }

    fn run_setup_fix(&mut self, fix: Fix, window: &mut Window, cx: &mut Context<Self>) {
        match fix {
            Fix::OpenUrl(url) => cx.open_url(url),
            Fix::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.setup_message("Copied. Paste it into a terminal.", false, cx);
            }
            Fix::UseMpv(p) => {
                self.settings
                    .update(cx, |v, cx| v.update_settings(cx, |s| s.mpv.path = Some(p)));
                self.sync_setup_fields(window, cx);
                self.recheck_setup(cx);
            }
            Fix::ClearMpvPath => {
                self.settings
                    .update(cx, |v, cx| v.update_settings(cx, |s| s.mpv.path = None));
                self.sync_setup_fields(window, cx);
                self.recheck_setup(cx);
            }
            Fix::BrowseMpv => self.browse_setup_exe(Tool::Mpv, cx),
            Fix::BrowseQbt => self.browse_setup_exe(Tool::QBittorrent, cx),
            Fix::TurnOnDetection => {
                self.settings.update(cx, |v, cx| {
                    v.update_settings(cx, |s| s.recognition.detection_enabled = true);
                });
            }
            Fix::AddIpcToConf => {
                let (msg, error) = self.settings.update(cx, |v, cx| v.mpv_conf_add(cx));
                let msg = if error {
                    msg
                } else {
                    "Added to mpv.conf. Restart mpv if it is open.".to_string()
                };
                self.setup_message(msg, error, cx);
                self.recheck_setup(cx);
            }
            Fix::RepointMpvConf => {
                let (exe, name) = {
                    let m = &self.state.read(cx).settings.mpv;
                    (m.path.clone(), m.ipc_name.clone())
                };
                let msg = match seiton_player::launch::config_path(exe.as_deref()) {
                    None => ("Could not find the mpv config folder.".to_string(), true),
                    Some(path) => match seiton_player::launch::replace_ipc_server(&path, &name) {
                        Ok(b) => {
                            tracing::info!("edited {}, backup {}", path.display(), b.display());
                            (
                                "Fixed mpv.conf. Restart mpv if it is open.".to_string(),
                                false,
                            )
                        }
                        Err(e) => (format!("Could not edit {}: {e}", path.display()), true),
                    },
                };
                self.setup_message(msg.0, msg.1, cx);
                self.recheck_setup(cx);
            }
            Fix::UseQbittorrent => {
                self.state.update(cx, |s, _| {
                    s.update_torrent_settings(|t| t.download.client = ClientKind::QBittorrent)
                });
                self.recheck_setup(cx);
            }
            Fix::UseQbt(p) => {
                let p = p.display().to_string();
                self.state.update(cx, |s, _| {
                    s.update_torrent_settings(|t| t.clients.qbittorrent.path = p)
                });
                self.sync_setup_fields(window, cx);
                self.recheck_setup(cx);
            }
            Fix::StartQbt(p) => self.start_qbt(&p, None, cx),
            Fix::UseQbtPort(port) => {
                self.state.update(cx, |s, _| {
                    s.update_torrent_settings(|t| t.clients.qbittorrent.port = port)
                });
                self.sync_setup_fields(window, cx);
                self.recheck_setup(cx);
            }
            Fix::EnableWebUi => {
                let (port, host, has_login) = {
                    let q = &self.state.read(cx).torrent.settings.clients.qbittorrent;
                    (q.port, q.host.clone(), !q.username.trim().is_empty())
                };
                let port = port.to_string();
                let mut values = vec![
                    (qbit_config::KEY_ENABLED, "true"),
                    (qbit_config::KEY_PORT, port.as_str()),
                ];
                // Only this computer: no login needed, and nothing else can reach it.
                if is_local_host(&host) {
                    values.push((qbit_config::KEY_ADDRESS, "127.0.0.1"));
                    if !has_login {
                        values.push((qbit_config::KEY_LOCALHOST_AUTH, "false"));
                    }
                }
                self.edit_qbt_config(&values, "Turned on qBittorrent's Web UI", cx);
            }
            Fix::SkipLocalLogin => self.edit_qbt_config(
                &[(qbit_config::KEY_LOCALHOST_AUTH, "false")],
                "qBittorrent no longer asks programs on this computer to log in",
                cx,
            ),
            Fix::OpenClientSettings => {
                self.setup.open = false;
                self.open_torrent_settings_at(crate::pages::settings::TorrentTab::Clients, cx);
            }
        }
        cx.notify();
    }

    /// Edit qBittorrent's settings file, which needs qBittorrent closed, then start it again.
    fn edit_qbt_config(&mut self, values: &[(&str, &str)], done: &str, cx: &mut Context<Self>) {
        if programs::is_running(Program::QBittorrent) == Some(true) {
            self.setup_message(
                "Close qBittorrent first (File > Exit, or Exit from its tray icon), then press \
                 the button again. qBittorrent saves its settings when it quits and would undo \
                 the change.",
                true,
                cx,
            );
            return;
        }
        let facts = self.setup.qbt.clone().unwrap_or_default();
        let Some(path) = facts.config_path.clone() else {
            self.setup_message(
                "Could not find qBittorrent's settings. Start qBittorrent once, then try again.",
                true,
                cx,
            );
            return;
        };
        match qbit_config::edit_preferences(&path, values) {
            Ok(backup) => {
                // The backup sits next to the file; the dialog keeps the message short.
                tracing::info!("edited {}, backup {}", path.display(), backup.display());
                let msg = format!("{done}.");
                match facts.exe() {
                    Some(exe) => {
                        let exe = exe.clone();
                        self.start_qbt(&exe, Some(msg), cx);
                    }
                    None => {
                        self.setup_message(format!("{msg} Start qBittorrent now."), false, cx);
                        self.recheck_setup(cx);
                    }
                }
            }
            Err(e) => {
                self.setup_message(format!("Could not edit {}: {e}", path.display()), true, cx)
            }
        }
    }

    fn start_qbt(&mut self, exe: &Path, before: Option<String>, cx: &mut Context<Self>) {
        let prefix = before.map(|m| format!("{m} ")).unwrap_or_default();
        match programs::start(exe) {
            Ok(()) => {
                self.setup_message(format!("{prefix}Starting qBittorrent..."), false, cx);
                self.recheck_setup(cx);
                self.recheck_setup_later(cx);
            }
            Err(e) => self.setup_message(
                format!("{prefix}Could not start {}: {e}", exe.display()),
                true,
                cx,
            ),
        }
    }

    /// Pick the mpv or qBittorrent executable, save it and check again.
    fn browse_setup_exe(&mut self, tool: Tool, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                match tool {
                    Tool::Mpv => "Select mpv",
                    Tool::QBittorrent => "Select qBittorrent",
                }
                .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(p) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let fix = match tool {
                    Tool::Mpv => Fix::UseMpv(p),
                    Tool::QBittorrent => Fix::UseQbt(p),
                };
                this.run_setup_fix(fix, window, cx);
            });
        })
        .detach();
    }

    fn setup_live(&self, cx: &Context<Self>) -> Live {
        let s = self.state.read(cx);
        let q = &s.torrent.settings.clients.qbittorrent;
        Live {
            detection_enabled: s.settings.recognition.detection_enabled,
            mpv_connected: s.now.connected,
            client: s.torrent.settings.download.client,
            qbt_host: q.host.clone(),
            qbt_port: q.port,
            qbt_has_login: !q.username.trim().is_empty(),
            qbt_test: self.setup.qbt_test.clone(),
        }
    }

    /// The dialog (#291): one line per program, its state in a few words and at most two
    /// buttons. The longer explanation is the line's tooltip.
    pub(crate) fn render_setup_helper(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.setup.open.then_some(());
        let (shown, moving) = self.setup_fx.sync(open.as_ref(), cx.reduce_motion());
        if moving {
            window.request_animation_frame();
        }
        let ((), phase) = shown?;
        let theme = Theme::of(cx).clone();
        let live = self.setup_live(cx);
        let mpv = ("mpv", summary(&mpv_checks(self.setup.mpv.as_ref(), &live)));
        let qbt = (
            "qBittorrent",
            summary(&qbt_checks(self.setup.qbt.as_ref(), &live)),
        );
        let lines = match self.setup.focus {
            Tool::Mpv => [mpv, qbt],
            Tool::QBittorrent => [qbt, mpv],
        };
        let mut list = div().flex().flex_col();
        for (i, (name, line)) in lines.into_iter().enumerate() {
            list = list.child(self.setup_line(&theme, i, name, line, cx));
        }
        let message = self.setup.message.clone();
        let card = dialog_card(&theme)
            .id("setup-card")
            .w(px(460.0))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.setup.open = false;
                cx.notify();
            }))
            .child(dialog_title(&theme, "Set up mpv and qBittorrent"))
            .child(list)
            .when_some(message, |el, (text, error)| {
                el.child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(if error {
                            theme.danger
                        } else {
                            theme.text_muted
                        })
                        .child(text),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(layout::SPACE_SM))
                    .child(
                        btn_ghost(&theme, "Check again")
                            .id("setup-recheck")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.setup.message = None;
                                this.recheck_setup(cx);
                            })),
                    )
                    .child(
                        btn_primary(&theme, "Done")
                            .id("setup-done")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.setup.open = false;
                                cx.notify();
                            })),
                    ),
            );
        Some(seiton_ui::dialog::modal_phase(
            "setup-helper",
            window.viewport_size(),
            div().child(card),
            phase,
        ))
    }

    fn setup_line(
        &mut self,
        theme: &Theme,
        index: usize,
        name: &'static str,
        line: Summary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (glyph, color) = match line.status {
            Status::Ok | Status::Optional => (Icon::Check, theme.success),
            Status::Checking => (Icon::Spinner, theme.text_faint),
            Status::Problem => (Icon::Warning, theme.warning),
        };
        let problem = line.status == Status::Problem;
        let mut buttons = div().flex().flex_row().gap(px(layout::SPACE_SM));
        for (j, (label, fix)) in line.fixes.into_iter().enumerate() {
            let id = ElementId::from(SharedString::from(format!("setup-{index}-{j}")));
            let button = if problem && j == 0 {
                btn_primary(theme, label)
            } else {
                btn_ghost(theme, label)
            };
            buttons = buttons.child(button.id(id).on_click(
                cx.listener(move |this, _, window, cx| this.run_setup_fix(fix.clone(), window, cx)),
            ));
        }
        let text = div()
            .id(ElementId::from(SharedString::from(format!(
                "setup-text-{index}"
            ))))
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(name),
            )
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(line.text),
            )
            .when(!line.detail.is_empty(), |el| {
                el.tooltip(seiton_ui::dialog::text_tooltip(line.detail))
            });
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_MD))
            .py(px(layout::SPACE_MD))
            .when(index > 0, |el| el.border_t_1().border_color(theme.border))
            .child(div().text_color(color).child(icon(glyph)))
            .child(text)
            .child(buttons)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live() -> Live {
        Live {
            detection_enabled: true,
            mpv_connected: false,
            client: ClientKind::QBittorrent,
            qbt_host: "127.0.0.1".into(),
            qbt_port: 8080,
            qbt_has_login: false,
            qbt_test: Some(Ok("v5.0.2".into())),
        }
    }

    fn mpv(on_path: bool) -> MpvFacts {
        let exe = PathBuf::from("/usr/bin/mpv");
        MpvFacts {
            on_path: on_path.then(|| exe.clone()),
            found: vec![exe],
            version: on_path.then(|| Ok("mpv v0.39.0 Copyright".into())),
            conf_path: Some("/home/a/.config/mpv/mpv.conf".into()),
            expected_ipc: "/run/user/1/seiton-mpv".into(),
            ..Default::default()
        }
    }

    fn fixes(c: &Check) -> Vec<&Fix> {
        c.fixes.iter().map(|(_, f)| f).collect()
    }

    #[test]
    fn mpv_ready() {
        let mut f = mpv(true);
        f.conf_ipc = Some("/run/user/1/seiton-mpv".into());
        let checks = mpv_checks(Some(&f), &live());
        assert_eq!(overall(&checks), Status::Ok);
        assert_eq!(checks[0].detail, "mpv v0.39.0 at /usr/bin/mpv");
    }

    #[test]
    fn mpv_installed_but_not_on_path() {
        let checks = mpv_checks(Some(&mpv(false)), &live());
        assert_eq!(checks[0].status, Status::Problem);
        assert_eq!(fixes(&checks[0])[0], &Fix::UseMpv("/usr/bin/mpv".into()));
    }

    #[test]
    fn mpv_missing_offers_the_download() {
        let f = MpvFacts {
            install_command: Some("sudo apt install mpv".into()),
            ..Default::default()
        };
        let checks = mpv_checks(Some(&f), &live());
        assert_eq!(checks[0].title, "Not installed");
        assert!(matches!(fixes(&checks[0])[0], Fix::OpenUrl(_)));
        assert_eq!(
            fixes(&checks[0])[1],
            &Fix::Copy("sudo apt install mpv".into())
        );
        // Without a config folder the optional row says so and offers nothing.
        assert!(checks[2].fixes.is_empty());
    }

    #[test]
    fn mpv_conf_mismatch_and_missing_line() {
        let mut f = mpv(true);
        f.conf_ipc = Some("/tmp/mpvsocket".into());
        let checks = mpv_checks(Some(&f), &live());
        assert_eq!(checks[2].status, Status::Problem);
        assert_eq!(fixes(&checks[2]), [&Fix::RepointMpvConf]);
        f.conf_ipc = None;
        let checks = mpv_checks(Some(&f), &live());
        assert_eq!(checks[2].status, Status::Optional);
        assert_eq!(overall(&checks), Status::Optional);
    }

    #[test]
    fn mpv_detection_off() {
        let l = Live {
            detection_enabled: false,
            ..live()
        };
        let checks = mpv_checks(None, &l);
        assert_eq!(checks[0].status, Status::Checking);
        assert_eq!(fixes(&checks[1]), [&Fix::TurnOnDetection]);
    }

    #[test]
    fn mpv_wrong_configured_path_falls_back_to_path() {
        let mut f = mpv(true);
        f.configured = Some("/opt/gone/mpv".into());
        let checks = mpv_checks(Some(&f), &live());
        assert_eq!(fixes(&checks[0])[0], &Fix::ClearMpvPath);
    }

    fn qbt() -> QbtFacts {
        QbtFacts {
            found: vec!["/usr/bin/qbittorrent".into()],
            running: Some(false),
            config_path: Some("/home/a/.config/qBittorrent/qBittorrent.conf".into()),
            webui: Some(WebUiConfig {
                enabled: Some(true),
                port: Some(8080),
                localhost_auth: Some(false),
                username: None,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn qbt_ready_suggests_remembering_the_executable() {
        let checks = qbt_checks(Some(&qbt()), &live());
        assert_eq!(overall(&checks), Status::Optional);
        assert_eq!(
            fixes(&checks[0]),
            [&Fix::UseQbt("/usr/bin/qbittorrent".into())]
        );
        assert_eq!(checks.last().unwrap().title, "Seiton is connected");
    }

    #[test]
    fn qbt_web_ui_off_and_closed() {
        let mut f = qbt();
        f.webui.as_mut().unwrap().enabled = None;
        let l = Live {
            qbt_test: Some(Err(ClientError::Unreachable("x".into()))),
            ..live()
        };
        let checks = qbt_checks(Some(&f), &l);
        assert_eq!(checks[1].title, "Web UI is off");
        assert_eq!(fixes(&checks[1]), [&Fix::EnableWebUi]);
        let conn = checks.last().unwrap();
        assert_eq!(conn.detail, "qBittorrent is closed.");
        assert_eq!(fixes(conn), [&Fix::StartQbt("/usr/bin/qbittorrent".into())]);
    }

    #[test]
    fn qbt_port_mismatch() {
        let mut f = qbt();
        f.webui.as_mut().unwrap().port = Some(8081);
        let checks = qbt_checks(Some(&f), &live());
        assert_eq!(fixes(&checks[1]), [&Fix::UseQbtPort(8081)]);
    }

    #[test]
    fn qbt_login() {
        let mut f = qbt();
        f.webui.as_mut().unwrap().localhost_auth = None;
        let l = Live {
            qbt_test: Some(Err(ClientError::Auth)),
            ..live()
        };
        let checks = qbt_checks(Some(&f), &l);
        assert_eq!(checks[1].title, "Asks for a login");
        assert_eq!(checks.last().unwrap().title, "Login rejected");
    }

    #[test]
    fn qbt_missing() {
        let f = QbtFacts {
            running: Some(false),
            ..Default::default()
        };
        let l = Live {
            qbt_test: Some(Err(ClientError::Unreachable("x".into()))),
            ..live()
        };
        let checks = qbt_checks(Some(&f), &l);
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].title, "Not installed");
    }

    #[test]
    fn qbt_other_client_and_remote_host() {
        let l = Live {
            client: ClientKind::Transmission,
            ..live()
        };
        let checks = qbt_checks(Some(&qbt()), &l);
        assert_eq!(fixes(&checks[0]), [&Fix::UseQbittorrent]);
        // A remote qBittorrent: only the connection counts.
        let l = Live {
            qbt_host: "http://nas.local".into(),
            qbt_test: Some(Err(ClientError::Unreachable("x".into()))),
            ..live()
        };
        let checks = qbt_checks(Some(&qbt()), &l);
        assert_eq!(checks.len(), 1);
        assert_eq!(fixes(&checks[0]), [&Fix::OpenClientSettings]);
    }

    #[test]
    fn summary_picks_the_first_problem() {
        let f = MpvFacts::default();
        let s = summary(&mpv_checks(Some(&f), &live()));
        assert_eq!(s.status, Status::Problem);
        assert_eq!(s.text, "Not installed");
        assert_eq!(s.fixes.len(), 2);
        let mut f = mpv(true);
        f.conf_ipc = None;
        let s = summary(&mpv_checks(Some(&f), &live()));
        assert_eq!((s.status, s.text.as_str()), (Status::Ok, "Ready"));
        assert_eq!(s.fixes[0].1, Fix::AddIpcToConf);
        assert_eq!(summary(&mpv_checks(None, &live())).text, "Checking...");
    }

    #[test]
    fn local_hosts() {
        for h in [
            "127.0.0.1",
            "localhost:8080",
            "http://localhost/",
            "[::1]:80",
            "",
        ] {
            assert!(is_local_host(h), "{h}");
        }
        for h in ["192.168.1.5", "https://nas.local", "seedbox.example"] {
            assert!(!is_local_host(h), "{h}");
        }
    }
}
