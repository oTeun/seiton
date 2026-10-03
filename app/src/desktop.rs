//! Tray, close/minimize-to-tray, start minimized and single-instance "show" requests
//! (SHELL-01/07/08). The window is hidden through its native handle (gpui has no hide on
//! Windows); the tray brings it back.

use gpui::{App, Entity, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use seiton_platform::tray::{Tray, TrayEvent};

use crate::nav::Page;
use crate::state::AppState;

fn raw(window: &Window) -> Option<RawWindowHandle> {
    HasWindowHandle::window_handle(window)
        .ok()
        .map(|h| h.as_raw())
}

/// Show and focus the main window.
pub fn show_main_window(cx: &mut App) {
    if let Some(handle) = cx.windows().first().copied() {
        let _ = handle.update(cx, |_, window, _| {
            if let Some(h) = raw(window) {
                seiton_platform::window::show(&h);
            }
            window.activate_window();
        });
    }
}

fn hide_to_tray(window: &Window) {
    if let Some(h) = raw(window) {
        seiton_platform::window::hide(&h);
    }
}

/// Create the tray, route its events, install close-to-tray, honour start-minimized, and
/// answer single-instance show requests.
pub fn init(
    state: &Entity<AppState>,
    show_requests: Option<async_channel::Receiver<()>>,
    cx: &mut App,
) {
    match Tray::new() {
        Ok((tray, rx)) => {
            state.update(cx, |s, _| s.tray = Some(tray));
            let weak = state.downgrade();
            cx.spawn(async move |cx| {
                while let Ok(ev) = rx.recv().await {
                    cx.update(|cx| match ev {
                        TrayEvent::Open => show_main_window(cx),
                        TrayEvent::Settings => {
                            show_main_window(cx);
                            let _ = weak.update(cx, |s, cx| s.navigate(Page::Settings, cx));
                        }
                        TrayEvent::Exit => cx.quit(),
                    });
                }
            })
            .detach();
        }
        Err(e) => tracing::info!("no tray: {e}"),
    }

    let has_tray = state.read(cx).tray.is_some() && seiton_platform::window::CAN_HIDE;
    if let Some(handle) = cx.windows().first().copied() {
        let st = state.clone();
        let _ = handle.update(cx, move |_, window, cx| {
            // SHELL-08 close-to-tray: keep running in the tray instead of quitting.
            window.on_window_should_close(cx, move |window, cx| {
                let close_to_tray = st.read(cx).settings.app.close_to_tray;
                if close_to_tray && has_tray {
                    hide_to_tray(window);
                    false
                } else {
                    true
                }
            });
        });
    }
    let start_min = state.read(cx).settings.app.start_minimized;
    // SHELL-08 start minimized (only when the tray can bring the window back).
    if start_min
        && has_tray
        && let Some(handle) = cx.windows().first().copied()
    {
        let _ = handle.update(cx, |_, window, _| hide_to_tray(window));
    }

    if let Some(rx) = show_requests {
        cx.spawn(async move |cx| {
            while rx.recv().await.is_ok() {
                cx.update(show_main_window);
            }
        })
        .detach();
    }
}

/// SHELL-08 minimize-to-tray: a minimized window is hidden instead.
pub fn after_activation_change(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let s = state.read(cx);
    if !s.settings.app.minimize_to_tray || s.tray.is_none() || !seiton_platform::window::CAN_HIDE {
        return;
    }
    if let Some(h) = raw(window)
        && seiton_platform::window::is_minimized(&h)
    {
        seiton_platform::window::hide(&h);
    }
}
