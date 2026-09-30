//! seiton-platform: everything OS-specific lives here (SHELL-24).
//!
//! * [`secrets`]: the AniList token in the OS credential store (Windows Credential Manager,
//!   macOS Keychain, Linux keyutils); never on disk in plain text.

pub mod secrets;
