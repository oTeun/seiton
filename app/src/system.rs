//! Shell extras that are not pages: window title (SHELL-10), autostart (SHELL-09), update
//! check (SHELL-12), airing notifications (AIR-06), failed-update notifications with retry
//! (SYNC-11), notification click routing and the history cap (HIST-04). UI-only state lives in the [`SystemState`] global.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use gpui::{App, BorrowAppContext as _, Context, Entity, Global};
use seiton_core::{AnimeId, ListStatus};
use seiton_platform::update::InstallKind;
use seiton_sync::{Connectivity, ReleaseInfo, UpdatePackage, select_signed_assets};

use crate::airing::{BACKLOG_SECS, MAX_SLEEP_SECS, plan_airing, sleep_secs};
use crate::nav::Page;
use crate::state::{AppState, OrLog};

/// kv key: airing notifications were handled up to this unix time.
const AIRING_KEY: &str = "notify.airing_until";
/// kv key: latest version announced with a desktop notification (#362, notify once per release).
const UPDATE_NOTIFIED_KEY: &str = "update.notified_version";

#[derive(Clone, Debug, Default)]
pub enum UpdateStatus {
    #[default]
    Unknown,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Downloading {
        release: ReleaseInfo,
        downloaded: u64,
        total: Option<u64>,
    },
    ReadyToInstall {
        release: ReleaseInfo,
        path: PathBuf,
        kind: InstallKind,
    },
    Applying(String),
    Failed(String),
}

#[derive(Default)]
pub struct SystemState {
    pub update: UpdateStatus,
    /// Anime whose failure was already announced this session (SYNC-11, no spam on retries).
    failed_notified: HashSet<AnimeId>,
}

impl Global for SystemState {}

pub fn system(cx: &App) -> &SystemState {
    cx.global::<SystemState>()
}

fn set_global(cx: &mut App, f: impl FnOnce(&mut SystemState)) {
    cx.update_global::<SystemState, _>(|g, _| f(g));
    cx.refresh_windows();
}

/// SHELL-10: "Seiton – Title #5", "(out of range)" past the episode count.
pub fn window_title(playing: Option<(&str, u32, Option<u32>)>) -> String {
    match playing {
        None => "Seiton".into(),
        Some((title, number, total)) => {
            let mut t = format!("Seiton \u{2013} {title}");
            if number > 0 {
                t.push_str(&format!(" #{number}"));
                if total.is_some_and(|n| n > 0 && number > n) {
                    t.push_str(" (out of range)");
                }
            }
            t
        }
    }
}

/// Apply the current playing title to the main window (used after reopening from tray on Wayland).
pub fn sync_window_title(state: &Entity<AppState>, cx: &mut App) {
    let title = {
        let s = state.read(cx);
        window_title(
            s.now
                .playing()
                .map(|r| (r.title.as_ref(), r.number, r.total)),
        )
    };
    if let Some(h) = cx.windows().first().copied() {
        let _ = h.update(cx, |_, window, _| window.set_window_title(&title));
    }
}

/// SHELL-06 helper for autostart: the arguments worth forwarding (`--data-dir <dir>`).
pub fn autostart_args(args: &[String]) -> Vec<String> {
    args.iter()
        .position(|a| a == "--data-dir")
        .and_then(|i| args.get(i + 1))
        .map(|dir| {
            let dir = std::fs::canonicalize(dir)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| dir.clone());
            vec!["--data-dir".to_string(), dir]
        })
        .unwrap_or_default()
}

/// Start everything; call once after the window and tray exist.
pub fn init(state: &Entity<AppState>, cx: &mut App) {
    cx.set_global(SystemState::default());

    // Notification clicks (SHELL-04 show, SYNC-11 retry, AIR-06 schedule).
    let clicks = seiton_platform::shell::notification_clicks();
    let weak = state.downgrade();
    cx.spawn(async move |cx| {
        while let Ok(action) = clicks.recv().await {
            let weak = weak.clone();
            cx.update(move |cx| {
                if let Some(state) = weak.upgrade() {
                    route_click(&state, action.as_deref(), cx);
                }
            });
        }
    })
    .detach();

    // SHELL-10: follow the playing anime in the window title.
    let mut last = String::from("Seiton");
    cx.observe(state, move |state, cx| {
        let title = {
            let s = state.read(cx);
            window_title(
                s.now
                    .playing()
                    .map(|r| (r.title.as_ref(), r.number, r.total)),
            )
        };
        if title != last {
            last = title.clone();
            if let Some(h) = cx.windows().first().copied() {
                let _ = h.update(cx, |_, window, _| window.set_window_title(&title));
            }
        }
    })
    .detach();

    let (autostart, check, limit) = {
        let s = &state.read(cx).settings;
        (
            s.startup.autostart,
            s.startup.check_updates,
            s.history.limit,
        )
    };
    // SHELL-09: refresh the login entry so it points at this executable.
    if autostart {
        let args = autostart_args(&std::env::args().collect::<Vec<_>>());
        if let Err(e) = seiton_platform::autostart::set_enabled(true, &args) {
            tracing::warn!("could not refresh autostart: {e}");
        }
    }
    state.update(cx, |s, _| trim_history(s, limit));
    if check {
        let state = state.clone();
        cx.spawn(async move |cx| {
            // Let startup (list pull, library scan) go first.
            cx.background_executor().timer(Duration::from_secs(8)).await;
            cx.update(|cx| check_for_updates(&state, false, cx));
        })
        .detach();
    }
    start_airing_notifier(state, cx);
}

fn route_click(state: &Entity<AppState>, action: Option<&str>, cx: &mut App) {
    match action.and_then(|a| a.split_once(':')) {
        Some(("retry", id)) => {
            if let Ok(id) = id.parse::<u32>() {
                state.update(cx, |s, cx| {
                    let id = AnimeId(id);
                    let title = s.display_title(id);
                    if s.services.sync.retry_now(id) {
                        s.flash(format!("Retrying {title}\u{2026}"), false);
                    } else {
                        s.flash(format!("{title} is already synced"), false);
                    }
                    cx.notify();
                });
            }
        }
        // #285: "Start qBittorrent" on the "downloads are waiting" notification.
        Some(("torrents", "start-client")) => {
            let failed = state.update(cx, |s, cx| {
                let kind = s
                    .torrent
                    .client_wait
                    .as_ref()
                    .map_or(s.torrent.settings.download.client, |w| w.client);
                let started = s.start_torrent_client(kind);
                cx.notify();
                !started
            });
            // The error says what to do; show it with the Torrents page.
            if failed {
                crate::desktop::show_main_window(cx);
                state.update(cx, |s, cx| s.navigate(Page::Torrents, cx));
            }
        }
        Some(("torrents", _)) => {
            crate::desktop::show_main_window(cx);
            state.update(cx, |s, cx| s.navigate(Page::Torrents, cx));
        }
        Some(("airing", _)) => {
            crate::desktop::show_main_window(cx);
            state.update(cx, |s, cx| s.navigate(Page::Schedule, cx));
        }
        Some(("update", _)) => {
            crate::desktop::show_main_window(cx);
            state.update(cx, |s, cx| s.navigate(Page::Settings, cx));
        }
        _ => crate::desktop::show_main_window(cx),
    }
}

// ---- SYNC-11 / HIST-04 ---------------------------------------------------------------------

/// A queued update was rejected: notify once per anime, with a retry action.
pub fn on_update_failed(s: &mut AppState, id: AnimeId, error: &str, cx: &mut Context<AppState>) {
    if !s.settings.notifications.failed_updates || s.window_active {
        return;
    }
    let first = cx
        .try_global::<SystemState>()
        .is_some_and(|g| !g.failed_notified.contains(&id));
    if !first {
        return;
    }
    cx.update_global::<SystemState, _>(|g, _| {
        g.failed_notified.insert(id);
    });
    let title = s.display_title(id);
    seiton_platform::shell::notify_with_action(
        "Update failed",
        &format!("{title}: {error}"),
        "Retry",
        &format!("retry:{}", id.0),
    );
}

/// Apply the history cap (HIST-04).
pub fn trim_history(s: &mut AppState, limit: u32) {
    match s.services.store.history_trim(limit as usize) {
        Ok(0) => {}
        Ok(_) => s.refresh_log(),
        Err(e) => tracing::warn!("could not trim history: {e}"),
    }
}

/// After a queue change (an edit was saved, a push started or failed): keep the history within
/// its cap and re-read the queue and history once.
pub fn after_queue_changed(s: &mut AppState) {
    let limit = s.settings.history.limit;
    if limit > 0
        && let Err(e) = s.services.store.history_trim(limit as usize)
    {
        tracing::warn!("could not trim history: {e}");
    }
    s.refresh_log();
}

// ---- SHELL-09 ------------------------------------------------------------------------------

/// Toggle start-at-login; the setting only changes when the OS entry could be written.
pub fn set_autostart(s: &mut AppState, on: bool) {
    let args = autostart_args(&std::env::args().collect::<Vec<_>>());
    match seiton_platform::autostart::set_enabled(on, &args) {
        Ok(()) => {
            s.settings.startup.autostart = on;
            s.save_settings();
        }
        Err(e) => s.flash(
            format!(
                "Could not {} start at login: {e}",
                if on { "enable" } else { "disable" }
            ),
            true,
        ),
    }
}

// ---- SHELL-12 / #362 -----------------------------------------------------------------------

fn install_kind_to_package(kind: InstallKind) -> Option<UpdatePackage> {
    match kind {
        InstallKind::WindowsInstaller => Some(UpdatePackage::WindowsInstaller),
        InstallKind::WindowsPortable => Some(UpdatePackage::WindowsPortable),
        InstallKind::LinuxAppImage => Some(UpdatePackage::LinuxAppImage),
        InstallKind::External => None,
    }
}

/// Whether `release` has a cryptographically signed package matching this Seiton install.
pub fn can_self_update(release: &ReleaseInfo) -> bool {
    let Some(pkg) = install_kind_to_package(seiton_platform::update::current_install_kind()) else {
        return false;
    };
    select_signed_assets(release, pkg).is_some()
}

fn update_checker(
    state: &Entity<AppState>,
    cx: &App,
) -> Result<seiton_sync::UpdateChecker, String> {
    let proxy = state.read(cx).settings.proxy.clone();
    let cfg = seiton_anilist::HttpConfig {
        proxy: crate::services::proxy_config(&proxy),
        ..Default::default()
    };
    let client = cfg.build_client().map_err(|e| e.to_string())?;
    Ok(seiton_sync::UpdateChecker::new(client))
}

/// Ask GitHub for a newer release. Announces a newly detected version once via a desktop
/// notification, and only downloads in the background when `settings.startup.auto_update` is on.
pub fn check_for_updates(state: &Entity<AppState>, manual: bool, cx: &mut App) {
    if matches!(
        system(cx).update,
        UpdateStatus::Checking | UpdateStatus::Downloading { .. } | UpdateStatus::Applying(_)
    ) {
        return;
    }
    let checker = match update_checker(state, cx) {
        Ok(c) => c,
        Err(e) => {
            set_global(cx, |g| g.update = UpdateStatus::Failed(e));
            return;
        }
    };
    set_global(cx, |g| g.update = UpdateStatus::Checking);
    let task =
        gpui_tokio::Tokio::spawn(
            cx,
            async move { checker.check(env!("CARGO_PKG_VERSION")).await },
        );
    let state = state.clone();
    cx.spawn(async move |cx| {
        let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
        cx.update(|cx| {
            let mut auto_download: Option<ReleaseInfo> = None;
            let status = match result {
                Ok(Some(r)) => {
                    let (auto_on, store) = {
                        let s = state.read(cx);
                        (s.settings.startup.auto_update, s.services.store.clone())
                    };
                    // Notify once per detected version so startup checks do not nag repeatedly.
                    let already_notified = store
                        .kv_get(UPDATE_NOTIFIED_KEY)
                        .or_log("the last notified update version")
                        .as_deref()
                        == Some(r.version.as_str());
                    if !already_notified {
                        store
                            .kv_set(UPDATE_NOTIFIED_KEY, &r.version)
                            .or_log("the last notified update version");
                        seiton_platform::shell::notify_with_action(
                            "Seiton update available",
                            &format!(
                                "Seiton {} is available in Settings \u{203a} About.",
                                r.version
                            ),
                            "Update",
                            "update:open",
                        );
                    }
                    state.update(cx, |s, cx| {
                        s.flash(
                            format!(
                                "Seiton {} available \u{2014} see Settings \u{203a} About",
                                r.version
                            ),
                            false,
                        );
                        cx.notify();
                    });
                    if !manual && auto_on && can_self_update(&r) {
                        auto_download = Some(r.clone());
                    }
                    UpdateStatus::Available(r)
                }
                Ok(None) => {
                    if manual {
                        state.update(cx, |s, cx| {
                            s.flash("Up to date", false);
                            cx.notify();
                        });
                    }
                    UpdateStatus::UpToDate
                }
                Err(e) => {
                    if manual {
                        state.update(cx, |s, cx| {
                            s.flash(format!("Could not check for updates: {e}"), true);
                            cx.notify();
                        });
                    }
                    UpdateStatus::Failed(e)
                }
            };
            set_global(cx, |g| g.update = status);
            if let Some(release) = auto_download {
                download_update(&state, release, false, cx);
            }
        });
    })
    .detach();
}

/// Download and cryptographically verify `release` into `<data_dir>/updates/`. When
/// `apply_immediately` is true, installs and restarts as soon as verification passes; otherwise
/// leaves the verified package in [`UpdateStatus::ReadyToInstall`].
pub fn download_update(
    state: &Entity<AppState>,
    release: ReleaseInfo,
    apply_immediately: bool,
    cx: &mut App,
) {
    if matches!(
        system(cx).update,
        UpdateStatus::Downloading { .. } | UpdateStatus::Applying(_)
    ) {
        return;
    }
    let kind = seiton_platform::update::current_install_kind();
    let Some(pkg) = install_kind_to_package(kind) else {
        set_global(cx, |g| {
            g.update = UpdateStatus::Failed(
                "In-app updates are not supported for this install type.".into(),
            )
        });
        return;
    };
    let checker = match update_checker(state, cx) {
        Ok(c) => c,
        Err(e) => {
            set_global(cx, |g| g.update = UpdateStatus::Failed(e));
            return;
        }
    };
    let dest_dir = state.read(cx).services.dirs.root().join("updates");
    let (tx, rx) = async_channel::unbounded::<(u64, Option<u64>)>();

    let rel_for_progress = release.clone();
    set_global(cx, |g| {
        g.update = UpdateStatus::Downloading {
            release: release.clone(),
            downloaded: 0,
            total: None,
        };
    });
    cx.spawn(async move |cx| {
        while let Ok((downloaded, total)) = rx.recv().await {
            let rel = rel_for_progress.clone();
            cx.update(|cx| {
                set_global(cx, |g| {
                    if matches!(g.update, UpdateStatus::Downloading { .. }) {
                        g.update = UpdateStatus::Downloading {
                            release: rel,
                            downloaded,
                            total,
                        };
                    }
                });
            });
        }
    })
    .detach();

    let rel_for_dl = release.clone();
    let task = gpui_tokio::Tokio::spawn(cx, async move {
        checker
            .download_verified(&rel_for_dl, pkg, &dest_dir, |downloaded, total| {
                let _ = tx.try_send((downloaded, total));
            })
            .await
    });
    let state = state.clone();
    cx.spawn(async move |cx| {
        let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
        cx.update(|cx| match result {
            Ok(verified) => {
                if apply_immediately {
                    apply_downloaded_update(&state, verified.version, kind, verified.path, cx);
                } else {
                    let version = verified.version.clone();
                    set_global(cx, |g| {
                        g.update = UpdateStatus::ReadyToInstall {
                            release,
                            path: verified.path,
                            kind,
                        };
                    });
                    state.update(cx, |s, cx| {
                        s.flash(
                            format!(
                                "Seiton {version} ready \u{2014} restart from Settings \u{203a} About"
                            ),
                            false,
                        );
                        cx.notify();
                    });
                }
            }
            Err(e) => {
                set_global(cx, |g| g.update = UpdateStatus::Failed(e.clone()));
                state.update(cx, |s, cx| {
                    s.flash(format!("Update failed: {e}"), true);
                    cx.notify();
                });
            }
        });
    })
    .detach();
}

/// Apply an already-verified update package and quit Seiton so the new version can take over.
pub fn apply_downloaded_update(
    state: &Entity<AppState>,
    version: String,
    kind: InstallKind,
    path: PathBuf,
    cx: &mut App,
) {
    set_global(cx, |g| g.update = UpdateStatus::Applying(version));
    let forward = autostart_args(&std::env::args().collect::<Vec<_>>());
    match seiton_platform::update::apply_update(kind, &path, &forward) {
        Ok(()) => cx.quit(),
        Err(e) => {
            set_global(cx, |g| g.update = UpdateStatus::Failed(e.clone()));
            state.update(cx, |s, cx| {
                s.flash(format!("Could not install update: {e}"), true);
                cx.notify();
            });
        }
    }
}

// ---- AIR-06 --------------------------------------------------------------------------------

fn start_airing_notifier(state: &Entity<AppState>, cx: &mut App) {
    let weak = state.downgrade();
    cx.spawn(async move |cx| {
        loop {
            let Ok(secs) = weak.update(cx, airing_tick) else {
                break;
            };
            cx.background_executor()
                .timer(Duration::from_secs(secs))
                .await;
        }
    })
    .detach();
}

/// Announce episodes that aired since the last check; returns seconds until the next one.
fn airing_tick(s: &mut AppState, cx: &mut Context<AppState>) -> u64 {
    let now = AppState::now();
    let store = s.services.store.clone();
    let since = store
        .kv_get(AIRING_KEY)
        .or_log("the last airing check")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(now);
    store
        .kv_set(AIRING_KEY, &now.to_string())
        .or_log("the airing check time");
    let notify = s.settings.notifications.new_episodes;
    // Keep the cached schedule fresh for notifications and automatic downloads (no-op within
    // its TTL).
    if (notify || s.torrent.settings.automatic.enabled) && s.connectivity != Connectivity::Offline {
        let sync = s.services.sync.clone();
        gpui_tokio::Tokio::spawn(cx, async move {
            let _ = sync.refresh_schedule(false).await;
        })
        .detach();
    }
    if !notify {
        return MAX_SLEEP_SECS as u64;
    }
    let rows = store
        .airing_between(now - BACKLOG_SECS - 60, now + 30 * 86_400)
        .or_log("the airing schedule");
    let progress: HashMap<AnimeId, u32> = s
        .rows
        .iter()
        .filter(|r| matches!(r.entry.status, ListStatus::Current | ListStatus::Repeating))
        .map(|r| (r.anime.id, r.entry.progress))
        .collect();
    let plan = plan_airing(&rows, &progress, since, now);
    match plan.due.as_slice() {
        [] => {}
        [(id, ep, _)] => {
            let title = s
                .row(*id)
                .map_or_else(|| format!("#{id}"), |r| r.title.to_string());
            seiton_platform::shell::notify_with_action(
                "New episode aired",
                &format!("{title} \u{b7} Episode {ep}"),
                "Schedule",
                &format!("airing:{}", id.0),
            );
        }
        many => {
            let titles: Vec<String> = many
                .iter()
                .map(|(id, ep, _)| {
                    let t = s
                        .row(*id)
                        .map_or_else(|| format!("#{id}"), |r| r.title.to_string());
                    format!("{t} #{ep}")
                })
                .collect();
            seiton_platform::shell::notify_with_action(
                &format!("{} new episodes aired", many.len()),
                &titles.join(", "),
                "Schedule",
                "airing:all",
            );
        }
    }
    sleep_secs(plan.next_at, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_shows_episode_and_range() {
        assert_eq!(window_title(None), "Seiton");
        assert_eq!(
            window_title(Some(("Frieren", 5, Some(28)))),
            "Seiton \u{2013} Frieren #5"
        );
        assert_eq!(
            window_title(Some(("Frieren", 29, Some(28)))),
            "Seiton \u{2013} Frieren #29 (out of range)"
        );
        assert_eq!(
            window_title(Some(("One Piece", 1100, None))),
            "Seiton \u{2013} One Piece #1100"
        );
        assert_eq!(
            window_title(Some(("Movie", 0, Some(1)))),
            "Seiton \u{2013} Movie"
        );
    }

    #[test]
    fn autostart_forwards_only_the_data_dir() {
        let args: Vec<String> = ["seiton", "--debug", "--data-dir", "/nonexistent/x"]
            .map(String::from)
            .into();
        assert_eq!(autostart_args(&args), ["--data-dir", "/nonexistent/x"]);
        assert!(autostart_args(&["seiton".into(), "--verbose".into()]).is_empty());
    }
}
