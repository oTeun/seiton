//! Tray, close/minimize-to-tray, start minimized and single-instance "show" requests
//! (SHELL-01/07/08). On Windows and Linux X11 the window is hidden in place through its native
//! handle; on Linux Wayland (`xdg-shell` has no in-place hide on a raw `wl_surface`) the window
//! is closed while the app stays alive in the tray and reopened on demand.
//!
//! When no tray host is available (stock GNOME, missing session D-Bus) or the host disappears
//! while hidden, the window is never kept hidden without a way back.

use gpui::{App, Entity, Global, WeakEntity, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use seiton_platform::tray::{Tray, TrayEvent};
use seiton_platform::window::HideCapability;

use crate::nav::Page;
use crate::state::AppState;

struct DesktopState {
    state: WeakEntity<AppState>,
    /// True while the main window is hidden into the tray (either unmapped in place on
    /// Windows/X11, or closed-to-reopen on Wayland).
    hidden_in_tray: bool,
}

impl Global for DesktopState {}

fn raw(window: &Window) -> Option<RawWindowHandle> {
    HasWindowHandle::window_handle(window)
        .ok()
        .map(|h| h.as_raw())
}

fn window_capability(window: &Window) -> HideCapability {
    raw(window)
        .map(|h| seiton_platform::window::hide_capability(&h))
        .unwrap_or(HideCapability::None)
}

fn tray_available(state: &Entity<AppState>, cx: &App) -> bool {
    state.read(cx).tray.as_ref().is_some_and(Tray::is_available)
}

fn set_hidden_in_tray(hidden: bool, cx: &mut App) {
    if cx.has_global::<DesktopState>() {
        cx.global_mut::<DesktopState>().hidden_in_tray = hidden;
    }
}

/// Whether the main window is currently hidden into the tray. Used by `on_window_closed` so
/// Wayland close-to-tray keeps the process alive with zero open windows.
pub fn is_hidden_in_tray(cx: &App) -> bool {
    cx.try_global::<DesktopState>()
        .is_some_and(|d| d.hidden_in_tray)
}

/// True when the main window is hidden into the tray (either tracked via `DesktopState` or
/// currently unmapped on the OS display server).
fn needs_restore_on_host_lost(cx: &mut App) -> bool {
    if is_hidden_in_tray(cx) || cx.windows().is_empty() {
        return true;
    }
    if let Some(handle) = cx.windows().first().copied() {
        return handle
            .update(cx, |_, window, _| {
                raw(window).is_some_and(|h| seiton_platform::window::is_hidden(&h))
            })
            .unwrap_or(false);
    }
    false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloseAction {
    /// Let the window close and quit the process.
    CloseAndQuit,
    /// Keep the window alive and hide it in place (`HideCapability::Native`).
    HideNative,
    /// Close the window while keeping the process alive in the tray (`HideCapability::CloseAndReopen`).
    CloseToTray,
}

fn decide_close(close_to_tray: bool, has_tray: bool, cap: HideCapability) -> CloseAction {
    if !close_to_tray || !has_tray {
        return CloseAction::CloseAndQuit;
    }
    match cap {
        HideCapability::Native => CloseAction::HideNative,
        HideCapability::CloseAndReopen => CloseAction::CloseToTray,
        HideCapability::None => CloseAction::CloseAndQuit,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MinimizeAction {
    /// Normal OS minimize.
    Minimize,
    /// Hide the window in place into the tray (`HideCapability::Native`).
    HideNative,
    /// Close the window into the tray (`HideCapability::CloseAndReopen`).
    CloseToTray,
}

fn decide_minimize(minimize_to_tray: bool, has_tray: bool, cap: HideCapability) -> MinimizeAction {
    if !minimize_to_tray || !has_tray {
        return MinimizeAction::Minimize;
    }
    match cap {
        HideCapability::Native => MinimizeAction::HideNative,
        HideCapability::CloseAndReopen => MinimizeAction::CloseToTray,
        HideCapability::None => MinimizeAction::Minimize,
    }
}

/// Show and focus the main window, reopening it first if it was closed to the tray on Wayland.
pub fn show_main_window(cx: &mut App) {
    set_hidden_in_tray(false, cx);
    if let Some(handle) = cx.windows().first().copied() {
        let _ = handle.update(cx, |_, window, _| {
            if let Some(h) = raw(window) {
                seiton_platform::window::show(&h);
            }
            window.activate_window();
            window.refresh();
        });
        return;
    }
    let state = cx
        .try_global::<DesktopState>()
        .and_then(|d| d.state.upgrade());
    if let Some(state) = state {
        crate::open_main_window(state.clone(), cx);
        attach_window(&state, cx);
        crate::system::sync_window_title(&state, cx);
    }
}

fn hide_native(state: &Entity<AppState>, window: &Window, cx: &mut App) {
    if let Some(h) = raw(window) {
        set_hidden_in_tray(true, cx);
        state.update(cx, |s, _| s.window_active = false);
        seiton_platform::window::hide(&h);
    }
}

fn hide_close_and_reopen(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    set_hidden_in_tray(true, cx);
    state.update(cx, |s, _| s.window_active = false);
    window.remove_window();
}

/// Install the close-to-tray hook on the current main window. Called at startup and whenever
/// the window is reopened from the tray on Wayland.
pub fn attach_window(state: &Entity<AppState>, cx: &mut App) {
    let Some(handle) = cx.windows().first().copied() else {
        return;
    };
    let st = state.clone();
    let _ = handle.update(cx, move |_, window, cx| {
        // SHELL-08 close-to-tray: keep running in the tray instead of quitting.
        window.on_window_should_close(cx, move |window, cx| {
            let close_to_tray = st.read(cx).settings.app.close_to_tray;
            let action = decide_close(
                close_to_tray,
                tray_available(&st, cx),
                window_capability(window),
            );
            match action {
                CloseAction::HideNative => {
                    hide_native(&st, window, cx);
                    false
                }
                CloseAction::CloseToTray => {
                    set_hidden_in_tray(true, cx);
                    st.update(cx, |s, _| s.window_active = false);
                    true
                }
                CloseAction::CloseAndQuit => {
                    set_hidden_in_tray(false, cx);
                    true
                }
            }
        });
    });
}

/// Handle the Linux CSD titlebar close button. Unlike WM close, `window.remove_window()`
/// bypasses `on_window_should_close`, so route through the same close-to-tray decision here.
pub fn close_window(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let close_to_tray = state.read(cx).settings.app.close_to_tray;
    match decide_close(
        close_to_tray,
        tray_available(state, cx),
        window_capability(window),
    ) {
        CloseAction::HideNative => hide_native(state, window, cx),
        CloseAction::CloseToTray => hide_close_and_reopen(state, window, cx),
        CloseAction::CloseAndQuit => {
            set_hidden_in_tray(false, cx);
            window.remove_window();
        }
    }
}

/// Handle the Linux CSD titlebar minimize button, honouring minimize-to-tray directly when a
/// tray host is available.
pub fn minimize_window(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let minimize_to_tray = state.read(cx).settings.app.minimize_to_tray;
    match decide_minimize(
        minimize_to_tray,
        tray_available(state, cx),
        window_capability(window),
    ) {
        MinimizeAction::HideNative => hide_native(state, window, cx),
        MinimizeAction::CloseToTray => hide_close_and_reopen(state, window, cx),
        MinimizeAction::Minimize => window.minimize_window(),
    }
}

/// Create the tray, route its events, install close-to-tray, honour start-minimized, and
/// answer single-instance show requests.
pub fn init(
    state: &Entity<AppState>,
    show_requests: Option<async_channel::Receiver<()>>,
    cx: &mut App,
) {
    cx.set_global(DesktopState {
        state: state.downgrade(),
        hidden_in_tray: false,
    });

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
                        TrayEvent::HostLost => {
                            if needs_restore_on_host_lost(cx) {
                                show_main_window(cx);
                            }
                        }
                    });
                }
            })
            .detach();
        }
        Err(e) => tracing::info!("no tray: {e}"),
    }

    attach_window(state, cx);

    let start_min = state.read(cx).settings.app.start_minimized;
    // SHELL-08 start minimized (only when a live tray host can bring the window back). Decided
    // before the window shows, so this is the one place that waits for the first host probe.
    if start_min && let Some(handle) = cx.windows().first().copied() {
        if let Some(tray) = &state.read(cx).tray {
            tray.wait_ready();
        }
        let st = state.clone();
        let _ = handle.update(cx, move |_, window, cx| {
            match decide_close(true, tray_available(&st, cx), window_capability(window)) {
                CloseAction::HideNative => hide_native(&st, window, cx),
                CloseAction::CloseToTray => hide_close_and_reopen(&st, window, cx),
                CloseAction::CloseAndQuit => {}
            }
        });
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

/// SHELL-08 minimize-to-tray: a window minimized by the OS/WM is hidden instead (Windows and
/// Linux X11; Wayland `xdg-shell` does not report minimized state to clients).
pub fn after_activation_change(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if window.is_window_active() {
        // Guard against a stale FocusIn arriving right after an X11 unmap. Asked only while
        // hidden: it opens an X11 connection.
        if is_hidden_in_tray(cx)
            && !raw(window).is_some_and(|h| seiton_platform::window::is_hidden(&h))
        {
            set_hidden_in_tray(false, cx);
        }
        return;
    }
    let minimize_to_tray = state.read(cx).settings.app.minimize_to_tray;
    if !minimize_to_tray || !tray_available(state, cx) {
        return;
    }
    if let Some(h) = raw(window)
        && seiton_platform::window::hide_capability(&h) == HideCapability::Native
        && seiton_platform::window::is_minimized(&h)
    {
        hide_native(state, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_never_hides_without_live_tray_host() {
        for cap in [
            HideCapability::Native,
            HideCapability::CloseAndReopen,
            HideCapability::None,
        ] {
            assert_eq!(decide_close(true, false, cap), CloseAction::CloseAndQuit);
            assert_eq!(decide_close(false, true, cap), CloseAction::CloseAndQuit);
        }
    }

    #[test]
    fn close_uses_capability_when_enabled_with_host() {
        assert_eq!(
            decide_close(true, true, HideCapability::Native),
            CloseAction::HideNative
        );
        assert_eq!(
            decide_close(true, true, HideCapability::CloseAndReopen),
            CloseAction::CloseToTray
        );
        assert_eq!(
            decide_close(true, true, HideCapability::None),
            CloseAction::CloseAndQuit
        );
    }

    #[test]
    fn minimize_never_hides_without_live_tray_host() {
        for cap in [
            HideCapability::Native,
            HideCapability::CloseAndReopen,
            HideCapability::None,
        ] {
            assert_eq!(decide_minimize(true, false, cap), MinimizeAction::Minimize);
            assert_eq!(decide_minimize(false, true, cap), MinimizeAction::Minimize);
        }
        assert_eq!(
            decide_minimize(true, true, HideCapability::Native),
            MinimizeAction::HideNative
        );
        assert_eq!(
            decide_minimize(true, true, HideCapability::CloseAndReopen),
            MinimizeAction::CloseToTray
        );
        assert_eq!(
            decide_minimize(true, true, HideCapability::None),
            MinimizeAction::Minimize
        );
    }
}
