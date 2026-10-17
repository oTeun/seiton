//! Shell extras that are not pages: window title (SHELL-10), autostart (SHELL-09), update
//! check (SHELL-12), Taiga import (SHELL-14), airing notifications (AIR-06), failed-update
//! notifications with retry (SYNC-11), notification click routing and the history cap
//! (HIST-04). UI-only state lives in the [`SystemState`] global.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, BorrowAppContext as _, Context, Entity, Global};
use seiton_core::{AnimeId, ListStatus};
use seiton_import::{ImportPlan, TaigaData};
use seiton_sync::{Connectivity, ReleaseInfo};

use crate::airing::{BACKLOG_SECS, MAX_SLEEP_SECS, plan_airing, sleep_secs};
use crate::nav::Page;
use crate::state::{AppState, OrLog};

/// kv key: airing notifications were handled up to this unix time.
const AIRING_KEY: &str = "notify.airing_until";

#[derive(Clone, Debug, Default)]
pub enum UpdateStatus {
    #[default]
    Unknown,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Failed(String),
}

/// A read Taiga folder and what importing it would do.
pub struct ImportPreview {
    pub data: TaigaData,
    pub plan: ImportPlan,
}

#[derive(Clone, Default)]
pub enum ImportStatus {
    #[default]
    Idle,
    Reading,
    Preview(Arc<ImportPreview>),
    Importing,
    Done(Vec<String>),
    Failed(String),
}

#[derive(Default)]
pub struct SystemState {
    pub update: UpdateStatus,
    pub import: ImportStatus,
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
                    let title = s
                        .row(id)
                        .map_or_else(|| format!("#{id}"), |r| r.title.to_string());
                    if s.services.sync.retry_now(id) {
                        s.flash(format!("Retrying the update for {title}..."), false);
                    } else {
                        s.flash(format!("{title} has nothing left to send."), false);
                    }
                    cx.notify();
                });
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
    let title = s
        .row(id)
        .map_or_else(|| format!("#{id}"), |r| r.title.to_string());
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
        Err(e) => s.flash(format!("Could not change start at login: {e}"), true),
    }
}

// ---- SHELL-12 ------------------------------------------------------------------------------

/// Ask GitHub for a newer release. Never downloads anything; a found release shows a status
/// message and a link in Settings > About.
pub fn check_for_updates(state: &Entity<AppState>, manual: bool, cx: &mut App) {
    if matches!(system(cx).update, UpdateStatus::Checking) {
        return;
    }
    let proxy = state.read(cx).settings.proxy.clone();
    let cfg = seiton_anilist::HttpConfig {
        proxy: crate::services::proxy_config(&proxy),
        ..Default::default()
    };
    let client = match cfg.build_client() {
        Ok(c) => c,
        Err(e) => {
            set_global(cx, |g| g.update = UpdateStatus::Failed(e.to_string()));
            return;
        }
    };
    let checker = seiton_sync::UpdateChecker::new(client);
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
            let status = match result {
                Ok(Some(r)) => {
                    state.update(cx, |s, cx| {
                        s.flash(
                            format!("Seiton {} is available (Settings > About).", r.version),
                            false,
                        );
                        cx.notify();
                    });
                    UpdateStatus::Available(r)
                }
                Ok(None) => {
                    if manual {
                        state.update(cx, |s, cx| {
                            s.flash("Seiton is up to date.", false);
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
        });
    })
    .detach();
}

// ---- SHELL-14 ------------------------------------------------------------------------------

fn utc_offset() -> i32 {
    chrono::Local::now().offset().local_minus_utc()
}

/// Read a Taiga folder and plan the import (nothing is written yet).
pub fn preview_import(state: &Entity<AppState>, folder: PathBuf, cx: &mut App) {
    let store = state.read(cx).services.store.clone();
    set_global(cx, |g| g.import = ImportStatus::Reading);
    let task = cx.background_executor().spawn(async move {
        let data = seiton_import::read_dir(&folder, utc_offset()).map_err(|e| e.to_string())?;
        let local: HashMap<_, _> = store
            .list_entries()
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|e| (e.anime_id, e))
            .collect();
        let plan = seiton_import::plan(&data, &local);
        Ok::<_, String>(ImportPreview { data, plan })
    });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            set_global(cx, |g| {
                g.import = match result {
                    Ok(p) => ImportStatus::Preview(Arc::new(p)),
                    Err(e) => ImportStatus::Failed(e),
                }
            })
        });
    })
    .detach();
}

/// Carry out the previewed import.
pub fn run_import(state: &Entity<AppState>, cx: &mut App) {
    let ImportStatus::Preview(preview) = system(cx).import.clone() else {
        return;
    };
    set_global(cx, |g| g.import = ImportStatus::Importing);
    let result = state.update(cx, |s, cx| {
        let mut settings = s.settings.clone();
        let r = seiton_import::apply(
            &s.services.store,
            &preview.data,
            &preview.plan,
            &mut settings,
            AppState::now(),
        );
        if let Ok((sum, missing)) = &r {
            let folders_changed = settings.library.folders != s.settings.library.folders;
            let autostart = settings.startup.autostart;
            s.settings = settings;
            if sum.settings.iter().any(|n| n == "start at login") {
                set_autostart(s, autostart);
            }
            s.save_settings();
            s.reload_list();
            s.queue_len = s.services.store.queue_len().unwrap_or_else(|e| {
                tracing::warn!("could not read the update queue: {e}");
                s.queue_len
            });
            s.services.sync.synchronize();
            if folders_changed {
                s.rebuild_library(cx);
            }
            // Titles for entries Seiton has never seen (when online; otherwise the list
            // pull after the queue is sent fills them in).
            if s.connectivity != Connectivity::Offline && !missing.is_empty() {
                let sync = s.services.sync.clone();
                let missing = missing.clone();
                gpui_tokio::Tokio::spawn(cx, async move {
                    for id in missing {
                        let _ = sync.refresh_anime(id).await;
                    }
                })
                .detach();
            }
            s.flash("Taiga data imported.", false);
        }
        cx.notify();
        r.map(|(sum, _)| sum.lines()).map_err(|e| e.to_string())
    });
    set_global(cx, |g| {
        g.import = match result {
            Ok(lines) => ImportStatus::Done(lines),
            Err(e) => ImportStatus::Failed(e),
        }
    });
}

pub fn reset_import(cx: &mut App) {
    set_global(cx, |g| g.import = ImportStatus::Idle);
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
    let saved = store.kv_set(AIRING_KEY, &now.to_string());
    s.report(saved, "save the airing check time", cx);
    if !s.settings.notifications.new_episodes {
        return MAX_SLEEP_SECS as u64;
    }
    // Keep the cached schedule fresh while notifications are on (no-op within its TTL).
    if s.connectivity != Connectivity::Offline {
        let sync = s.services.sync.clone();
        gpui_tokio::Tokio::spawn(cx, async move {
            let _ = sync.refresh_schedule(false).await;
        })
        .detach();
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
                &format!("{title} episode {ep} is out."),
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
