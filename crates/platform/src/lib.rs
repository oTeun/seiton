//! seiton-platform: everything OS-specific lives here (SHELL-24).
//!
//! * [`secrets`]: the AniList token in the OS credential store (Windows Credential Manager,
//!   macOS Keychain, Linux keyutils); never on disk in plain text.
//! * [`tray`]: tray icon, menu and recognized badge (Windows/macOS via `tray-icon`, Linux via
//!   StatusNotifierItem + DBusMenu over `zbus`).
//! * [`instance`]: single instance via a named pipe / Unix socket.
//! * [`shell`]: desktop notifications and "open folder".
//! * [`autostart`]: start at login (Run key / XDG autostart / LaunchAgent).
//! * [`disk`]: the room left on a drive.
//! * [`window`]: native hide/show for close/minimize-to-tray.
//! * [`network`]: OS network-change hint for offline detection (DATA-09; Windows connectivity
//!   hint, NetworkManager on Linux).
//! * [`torrent_client`]: where qBittorrent or Transmission is installed (App Paths, Program
//!   Files, `PATH`), so a download can start it (#285).
//! * [`programs`]: finding mpv and qBittorrent for the setup helper.
//! * [`update`]: install-type detection and applying verified in-app updates (#362).

pub mod accessibility;
pub mod autostart;
pub mod disk;
pub mod instance;
pub mod network;
pub mod programs;
pub mod secrets;
pub mod shell;
pub mod torrent_client;
pub mod tray;
pub mod update;
pub mod window;
