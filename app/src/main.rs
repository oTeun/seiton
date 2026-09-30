//! Seiton: a lightweight, offline-first anime tracker.

// No console window for release builds on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod actions;
mod chrome;
mod desktop;
mod geometry;
mod nav;
mod nowbar;
mod pages;
mod playing;
mod posters;
mod services;
mod shell;
mod sidebar;
mod state;
mod status;

use gpui::{
    App, AppContext as _, TitlebarOptions, WindowDecorations, WindowOptions, point, px, size,
};
use seiton_ui::theme::{Theme, layout};

use crate::actions::Quit;
use crate::shell::Shell;
use crate::state::AppState;

/// Process start, for the cold-start budget (first frame logged by the shell).
pub static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn main() {
    STARTED.get_or_init(std::time::Instant::now);
    let dirs = match services::data_dirs() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Seiton cannot create its data directory: {e}");
            std::process::exit(1);
        }
    };
    let _log_guard = services::init_logging(&dirs);
    let settings = seiton_store::Settings::load(&dirs.settings_path()).unwrap_or_else(|e| {
        tracing::warn!("settings.json unreadable, using defaults: {e}");
        seiton_store::Settings::default()
    });
    let session = seiton_store::Session::load(&dirs.session_path()).unwrap_or_default();

    let app = gpui_platform::application().with_assets(seiton_ui::Assets);
    app.run(move |cx: &mut App| {
        gpui_tokio::init(cx);
        let runtime = gpui_tokio::Tokio::handle(cx);
        // SHELL-01: a second launch shows the running window and exits.
        let show_requests =
            match runtime.block_on(seiton_platform::instance::claim("seiton-instance")) {
                Ok(seiton_platform::instance::Claim::Secondary) => {
                    cx.quit();
                    return;
                }
                Ok(seiton_platform::instance::Claim::Primary(rx)) => Some(rx),
                Err(e) => {
                    tracing::warn!("single instance check failed: {e}");
                    None
                }
            };
        let (services, events) = match services::start(dirs, &settings, &runtime) {
            Ok(s) => s,
            Err(e) => {
                tracing::error!("startup failed: {e}");
                eprintln!("Seiton could not start: {e}");
                cx.quit();
                return;
            }
        };
        seiton_ui::init(cx);
        actions::bind_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        // Closing the last window ends the process (close-to-tray keeps the window alive).
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let state = cx.new(|_| AppState::new(services, settings, session));
        state::pump_events(&state, events, cx);
        open_main_window(state.clone(), cx);
        desktop::init(&state, show_requests, cx);
        playing::start_player(&state, cx);
        state.update(cx, |s, cx| s.rebuild_library(cx));
        cx.activate(true);
    });
}

fn open_main_window(state: gpui::Entity<AppState>, cx: &mut App) {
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
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        let shell = cx.new(|cx| Shell::new(state, window, cx));
        shell.update(cx, |shell, cx| {
            shell.focus(window, cx);
            shell.track_geometry(window, cx);
        });
        shell
    })
    .expect("failed to open the main window");
}
