//! Appearance preferences applied live (UI-16..19, SET-APP-02): the background and accent
//! colours the whole palette is derived from (#161), frosted/opaque surfaces, UI font and
//! base size, and reduced motion (System/On/Off, paused while the window is in the
//! background).
//!
//! The persisted choice lives in `settings.appearance`; this module keeps a global with
//! that choice and re-installs the theme, typography and gpui's reduce-motion flag whenever
//! it changes.

use gpui::{App, Entity, Global};
use seiton_store::settings::{AppearanceSettings, ReducedMotion, SurfaceStyle};
use seiton_ui::motion::{ReduceMotion, resolve_reduced_motion};
use seiton_ui::theme::{Surface, Theme, ThemePreset, parse_hex};
use seiton_ui::typography::Typography;

use crate::state::AppState;

/// The (background, accent) colours of `prefs`; the default theme's for any that does not
/// parse.
pub fn colours(prefs: &AppearanceSettings) -> (u32, u32) {
    (
        parse_hex(&prefs.background_color).unwrap_or(ThemePreset::DEFAULT.background),
        parse_hex(&prefs.accent_color).unwrap_or(ThemePreset::DEFAULT.accent),
    )
}

pub fn surface(style: SurfaceStyle) -> Surface {
    match style {
        SurfaceStyle::Frosted => Surface::Frosted,
        SurfaceStyle::Opaque => Surface::Opaque,
    }
}

pub fn motion(pref: ReducedMotion) -> ReduceMotion {
    match pref {
        ReducedMotion::System => ReduceMotion::System,
        ReducedMotion::On => ReduceMotion::On,
        ReducedMotion::Off => ReduceMotion::Off,
    }
}

struct AppearanceState {
    prefs: AppearanceSettings,
    system_reduces_motion: bool,
    window_active: bool,
}

impl Global for AppearanceState {}

/// Install the user's palette, typography and motion before the first window opens.
pub fn init(prefs: &AppearanceSettings, cx: &mut App) {
    cx.set_global(AppearanceState {
        prefs: prefs.clone(),
        system_reduces_motion: seiton_platform::accessibility::system_reduces_motion(),
        window_active: true,
    });
    apply(cx);
}

/// Whether the OS currently asks for reduced motion (for the settings hint).
pub fn system_reduces_motion(cx: &App) -> bool {
    cx.try_global::<AppearanceState>()
        .is_some_and(|s| s.system_reduces_motion)
}

/// Main-window focus changed: pause or resume animations, and re-read the OS motion
/// setting when focus returns (that is when it can have changed).
pub fn window_activation_changed(active: bool, cx: &mut App) {
    if !cx.has_global::<AppearanceState>() {
        return;
    }
    let state = cx.global_mut::<AppearanceState>();
    state.window_active = active;
    if active {
        state.system_reduces_motion = seiton_platform::accessibility::system_reduces_motion();
    }
    apply_motion(cx);
}

/// Change the persisted preferences, save `settings.json` and apply live.
pub fn update(state: &Entity<AppState>, cx: &mut App, f: impl FnOnce(&mut AppearanceSettings)) {
    change(state, cx, true, f);
}

/// Like [`update`] without writing `settings.json`: for a colour being dragged in the picker,
/// which saves once on release.
pub fn preview(state: &Entity<AppState>, cx: &mut App, f: impl FnOnce(&mut AppearanceSettings)) {
    change(state, cx, false, f);
}

fn change(
    state: &Entity<AppState>,
    cx: &mut App,
    save: bool,
    f: impl FnOnce(&mut AppearanceSettings),
) {
    let (prefs, changed) = state.update(cx, |s, cx| {
        let before = s.settings.appearance.clone();
        f(&mut s.settings.appearance);
        let changed = s.settings.appearance != before;
        if save {
            s.save_settings();
        }
        if changed || save {
            cx.notify();
        }
        (s.settings.appearance.clone(), changed)
    });
    if !changed {
        return;
    }
    if let Some(st) = cx.try_global::<AppearanceState>()
        && st.prefs == prefs
    {
        return;
    }
    if cx.has_global::<AppearanceState>() {
        cx.global_mut::<AppearanceState>().prefs = prefs;
        apply(cx);
    }
}

fn apply(cx: &mut App) {
    let Some(state) = cx.try_global::<AppearanceState>() else {
        return;
    };
    let (background, accent) = colours(&state.prefs);
    let wanted = (background, accent, surface(state.prefs.surface));
    let typography = Typography::new(&state.prefs.font_family, f32::from(state.prefs.font_size()));
    let mut changed = false;
    let current = cx
        .try_global::<Theme>()
        .map(|t| (t.background, t.accent_pick, t.surface_style));
    if current != Some(wanted) {
        let old_surface = current.map(|c| c.2);
        Theme::new(wanted.0, wanted.1, wanted.2).install(cx);
        if old_surface != Some(wanted.2) {
            reapply_window_background(cx);
        }
        changed = true;
    }
    if cx.try_global::<Typography>() != Some(&typography) {
        typography.install(cx);
        changed = true;
    }
    if changed {
        cx.refresh_windows();
    }
    apply_motion(cx);
}

fn apply_motion(cx: &mut App) {
    let Some(state) = cx.try_global::<AppearanceState>() else {
        return;
    };
    let reduced = resolve_reduced_motion(
        motion(state.prefs.reduced_motion),
        state.system_reduces_motion,
        state.prefs.pause_in_background,
        state.window_active,
    );
    // gpui refreshes every window only when the flag flips.
    cx.set_reduce_motion(reduced);
}

/// Push the theme's window material to every window. Deferred: the window handling a
/// settings click is checked out of `App` while its listener runs.
fn reapply_window_background(cx: &mut App) {
    cx.defer(|cx| {
        let wanted = Theme::of(cx).window_background();
        for window in cx.windows() {
            let _ = window.update(cx, |_, window, _| window.set_background_appearance(wanted));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_fall_back_to_the_default_theme() {
        let mut prefs = AppearanceSettings::default();
        assert_eq!(
            colours(&prefs),
            (ThemePreset::DEFAULT.background, ThemePreset::DEFAULT.accent)
        );
        prefs.background_color = "#ffd000".to_owned();
        prefs.accent_color = "nope".to_owned();
        assert_eq!(colours(&prefs), (0xffd000, ThemePreset::DEFAULT.accent));
    }
}
