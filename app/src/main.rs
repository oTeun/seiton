//! Seiton: a lightweight, offline-first anime tracker.

// No console window for release builds on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod actions;
mod airing;
mod anime_drag;
mod app_menu;
mod appearance;
mod chrome;
mod crash;
mod date_picker;
mod desktop;
mod episode_downloads;
mod geometry;
mod glow;
mod keymap;
mod library_folders;
mod library_ops;
mod list_rows;
mod nav;
mod nowbar;
mod pages;
mod palette;
mod player_runtime;
mod playing;
mod posters;
mod searchbox;
mod services;
mod setup_helper;
mod shell;
mod sidebar;
mod state;
mod status;
mod stills;
mod swipe;
mod system;
mod toasts;
mod torrent_service;

use gpui::{
    App, AppContext as _, TitlebarOptions, WindowDecorations, WindowOptions, point, px, size,
};
use seiton_ui::theme::{Theme, layout};

use crate::actions::Quit;
use crate::shell::Shell;
use crate::state::AppState;

/// Process start, for the cold-start budget (first frame logged by the shell).
pub static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Longest wait for the torrent client when quitting.
const QUIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// Log how long startup took to reach `stage` (`--debug` shows it).
pub fn startup_mark(stage: &str) {
    if let Some(start) = STARTED.get() {
        tracing::info!("startup: {stage} at {} ms", start.elapsed().as_millis());
    }
}

/// Keeps the tokio runtime built in `main` alive for the app's lifetime; shut down without
/// waiting when gpui drops its globals, like `gpui_tokio::init` does with its own runtime.
struct OwnedRuntime(Option<tokio::runtime::Runtime>);

impl gpui::Global for OwnedRuntime {}

impl Drop for OwnedRuntime {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

/// Report a startup failure where the user sees it: release builds have no console.
fn startup_failed(message: &str) {
    eprintln!("{message}");
    seiton_platform::shell::error_box("Seiton", message);
}

fn main() {
    STARTED.get_or_init(std::time::Instant::now);
    let dirs = match services::data_dirs() {
        Ok(d) => d,
        Err(e) => {
            startup_failed(&format!("Could not create data folder: {e}"));
            std::process::exit(1);
        }
    };
    // #191: before anything else can panic, so every panic leaves a report.
    crash::install(dirs.root());
    let _log_guard = services::init_logging(&dirs);
    // Same shape as `gpui_tokio::init`, built here so the instance check can run before gpui.
    let tokio_runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            startup_failed(&format!("Could not start background services: {e}"));
            std::process::exit(1);
        }
    };
    // SHELL-01, #248: claim the instance before anything touches the data folder (session,
    // database migrations and backup) or pays for platform start-up. A second launch only
    // asks the running window to show itself and exits.
    let instance = services::instance_name(dirs.root());
    let show_requests = match tokio_runtime.block_on(seiton_platform::instance::claim(&instance)) {
        Ok(seiton_platform::instance::Claim::Secondary) => {
            tracing::info!("another Seiton is running; asked it to show its window");
            return;
        }
        Ok(seiton_platform::instance::Claim::Primary(rx)) => Some(rx),
        Err(e) => {
            tracing::warn!("single instance check failed: {e}");
            None
        }
    };
    startup_mark("instance claimed");
    // #362: clean up a leftover `seiton.exe.old` from a previous portable self-update.
    seiton_platform::update::cleanup_old_binary();
    // #372: the first save replaces a file that cannot be read, so keep a copy and say so.
    let mut unreadable = None;
    let mut settings = seiton_store::Settings::load(&dirs.settings_path()).unwrap_or_else(|e| {
        tracing::warn!("settings.json unreadable, using defaults: {e}");
        let backup = seiton_store::settings::back_up(&dirs.settings_path());
        unreadable = Some(backup.unwrap_or_else(|e| {
            tracing::warn!("could not back up settings.json: {e}");
            dirs.settings_path()
        }));
        seiton_store::Settings {
            // Not a new install: no first-run steps (#155).
            onboarded: true,
            ..Default::default()
        }
    });
    // #249: the proxy password lives in the keyring; one left in settings.json moves there.
    if services::restore_proxy_password(&mut settings.proxy)
        && let Err(e) = settings.save(&dirs.settings_path())
    {
        tracing::warn!("could not rewrite settings.json without the proxy password: {e}");
    }
    let mut session = seiton_store::Session::load(&dirs.session_path()).unwrap_or_default();
    // #191: a crash log newer than the last one announced means the last run crashed.
    let crashed = crash::unseen(dirs.root(), session.crash_seen);
    if let Some(modified) = crashed {
        session.crash_seen = modified;
        // Saved now, so the toast shows once even if this run never saves the session.
        if let Err(e) = session.save(&dirs.session_path()) {
            tracing::warn!("could not save session: {e}");
        }
    }

    startup_mark("settings loaded");
    let preparing = std::thread::spawn({
        let (dirs, settings) = (dirs.clone(), settings.clone());
        move || {
            let prepared = services::prepare(dirs, &settings);
            startup_mark("store and list read");
            prepared
        }
    });
    let app = gpui_platform::application().with_assets(seiton_ui::Assets);
    startup_mark("platform created");
    app.run(move |cx: &mut App| {
        startup_mark("gpui running");
        // The runtime the instance listener already runs on; it lives as long as the app.
        let runtime = tokio_runtime.handle().clone();
        gpui_tokio::init_from_handle(cx, runtime.clone());
        cx.set_global(OwnedRuntime(Some(tokio_runtime)));
        let prepared = preparing
            .join()
            .unwrap_or_else(|_| Err("unexpected startup error".into()));
        let services::Prepared {
            services,
            events,
            torrent_events,
            list,
        } = match prepared {
            Ok(p) => p,
            Err(e) => {
                tracing::error!("startup failed: {e}");
                startup_failed(&format!(
                    "Seiton could not start: {e}\n\nData folder: {}",
                    dirs.root().display()
                ));
                cx.quit();
                return;
            }
        };
        // gpui gives quit futures 200 ms; the built-in torrent client needs a little longer to
        // write its resume data (#361). Returns at once when it is not running.
        cx.on_app_quit({
            let (torrents, runtime) = (services.torrents.clone(), runtime.clone());
            move |_| {
                // Made inside the runtime: tokio's timer needs it.
                let closed = async { tokio::time::timeout(QUIT_TIMEOUT, torrents.close()).await };
                if runtime.block_on(closed).is_err() {
                    tracing::warn!("the torrent client did not stop in time");
                }
                async {}
            }
        })
        .detach();
        services::spawn_sync(&services, &runtime);
        startup_mark("services started");
        seiton_ui::init(cx);
        appearance::init(&settings.appearance, cx);
        actions::bind_keys(cx);
        keymap::init(&settings.shortcuts, cx);
        app_menu::init(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        // Closing the last window ends the process unless it was hidden into the tray (Wayland
        // close-to-tray closes the surface and reopens it from the tray).
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() && !desktop::is_hidden_in_tray(cx) {
                cx.quit();
            }
        })
        .detach();

        if unreadable.is_some() {
            // Without library folders the first scan would clear the stored files, with what was
            // matched by hand, and restoring the backup does not bring those back.
            match services.store.local_file_roots() {
                Ok(roots) => settings.library.folders = roots.into_iter().map(Into::into).collect(),
                Err(e) => tracing::warn!("could not restore the library folders: {e}"),
            }
            // The backup was a rename: without a file the next start would be a new install.
            let path = dirs.settings_path();
            if !path.exists()
                && let Err(e) = settings.save(&path)
            {
                tracing::warn!("could not save settings: {e}");
            }
        }
        let crash_log = crash::path(dirs.root());
        let state = cx.new(|_| {
            let mut state = AppState::new(services, settings, session, list);
            if crashed.is_some() {
                state.flash_with_open(
                    "Seiton closed unexpectedly last time",
                    "Open crash log",
                    crash_log,
                );
            }
            if let Some(file) = unreadable {
                state.flash_with_open("Could not read settings", "Open backup", file);
            }
            state
        });
        startup_mark("list loaded");
        state::pump_events(&state, events, cx);
        torrent_service::start(&state, torrent_events, &runtime, cx);
        open_main_window(state.clone(), cx);
        startup_mark("window open");
        desktop::init(&state, show_requests, cx);
        // SHELL-04/09/10/12, SYNC-11, AIR-06: notification clicks, title, updates, airing.
        system::init(&state, cx);
        startup_mark("tray ready");
        playing::start_player(&state, cx);
        startup_mark("player watching");
        state.update(cx, |s, cx| s.start_library(cx));
        startup_mark("app ready");
        cx.activate(true);
    });
}

/// Window icon for X11 (`_NET_WM_ICON`). Windows takes it from the exe resource (build.rs);
/// Wayland shells look up the icon by `app_id` instead.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn window_icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    const PNG: &[u8] = include_bytes!("../../assets/icon/png/seiton-64.png");
    match image::load_from_memory_with_format(PNG, image::ImageFormat::Png) {
        Ok(icon) => Some(std::sync::Arc::new(icon.into_rgba8())),
        Err(e) => {
            tracing::warn!("window icon: {e}");
            None
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
fn window_icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    None
}

pub(crate) fn open_main_window(state: gpui::Entity<AppState>, cx: &mut App) {
    startup_mark("opening window");
    let window_bounds = geometry::initial_bounds(&state.read(cx).session.window, cx);
    let (min_w, min_h) = layout::WINDOW_MIN_SIZE;
    let options = WindowOptions {
        window_bounds: Some(window_bounds),
        window_min_size: Some(size(px(min_w), px(min_h))),
        titlebar: Some(TitlebarOptions {
            title: Some("Seiton".into()),
            // We draw our own titlebar; macOS keeps its traffic lights, inset to
            // centre on the 38 px strip (see `layout::TITLEBAR_TOP_PAD`).
            appears_transparent: true,
            traffic_light_position: Some(point(px(14.0), px(14.0))),
        }),
        app_owns_titlebar_drag: true,
        // Linux: request client-side decorations; the shell draws the caption
        // buttons and resize strips itself.
        window_decorations: cfg!(target_os = "linux").then_some(WindowDecorations::Client),
        window_background: Theme::of(cx).window_background(),
        app_id: Some("seiton".into()),
        icon: window_icon(),
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        startup_mark("native window created");
        let shell = cx.new(|cx| Shell::new(state, window, cx));
        shell.update(cx, |shell, cx| {
            shell.focus(window, cx);
            shell.track_geometry(window, cx);
        });
        shell
    })
    .expect("failed to open the main window");
}

#[cfg(test)]
mod tests {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    #[test]
    fn window_icon_decodes() {
        let icon = super::window_icon().expect("embedded icon decodes");
        assert_eq!(icon.dimensions(), (64, 64));
    }
}
