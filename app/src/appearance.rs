//! Appearance preferences applied live (UI-16..19, SET-APP-02): colour scheme
//! (System/Light/Dark), accent (preset or picked), background tint (light and dark),
//! frosted/opaque surfaces, UI font and base size,
//! and reduced motion (System/On/Off, paused while the window is in the background).
//!
//! The persisted choice lives in `settings.appearance`; this module keeps a global with
//! that choice plus what the OS last reported, and re-installs the theme, typography
//! and gpui's reduce-motion flag whenever either side changes.

use gpui::{App, Entity, Global, Window};
use seiton_store::settings::{
    AccentPreset, AppearanceSettings, BackgroundTint, ColorScheme, ReducedMotion, SurfaceStyle,
};
use seiton_ui::motion::{ReduceMotion, resolve_reduced_motion};
use seiton_ui::theme::{AccentColor, Appearance, Surface, Theme, Tint, parse_hex};
use seiton_ui::typography::Typography;

use crate::state::AppState;

/// Combine the user's scheme with the OS appearance.
pub fn resolve(scheme: ColorScheme, system: Appearance) -> Appearance {
    match scheme {
        ColorScheme::System => system,
        ColorScheme::Light => Appearance::Light,
        ColorScheme::Dark => Appearance::Dark,
    }
}

/// The accent for a preset; `custom` (`#rrggbb`) is the picked colour, used by
/// [`AccentPreset::Custom`] (indigo if it does not parse).
pub fn accent(preset: AccentPreset, custom: &str) -> AccentColor {
    match preset {
        AccentPreset::Zeron => AccentColor::Zeron,
        AccentPreset::Orange => AccentColor::Orange,
        AccentPreset::Amber => AccentColor::Amber,
        AccentPreset::Green => AccentColor::Green,
        AccentPreset::Cyan => AccentColor::Cyan,
        AccentPreset::Blue => AccentColor::Blue,
        AccentPreset::Pink => AccentColor::Pink,
        AccentPreset::Custom => parse_hex(custom).map_or(AccentColor::Zeron, AccentColor::Custom),
    }
}

/// The theme tint for a preset; `custom` as in [`accent`] (Paper if it does not parse).
pub fn tint(tint: BackgroundTint, custom: &str) -> Tint {
    match tint {
        BackgroundTint::Paper => Tint::Paper,
        BackgroundTint::Grey => Tint::Grey,
        BackgroundTint::Indigo => Tint::Indigo,
        BackgroundTint::Orange => Tint::Orange,
        BackgroundTint::Amber => Tint::Amber,
        BackgroundTint::Green => Tint::Green,
        BackgroundTint::Cyan => Tint::Cyan,
        BackgroundTint::Blue => Tint::Blue,
        BackgroundTint::Pink => Tint::Pink,
        BackgroundTint::Crimson => Tint::Crimson,
        BackgroundTint::Custom => parse_hex(custom).map_or(Tint::Paper, Tint::Custom),
    }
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

/// The scheme that flips the currently shown appearance (palette / Ctrl+Shift+L).
pub fn toggled(current: Appearance) -> ColorScheme {
    match current {
        Appearance::Dark => ColorScheme::Light,
        Appearance::Light => ColorScheme::Dark,
    }
}

struct AppearanceState {
    prefs: AppearanceSettings,
    system: Appearance,
    system_reduces_motion: bool,
    window_active: bool,
}

impl Global for AppearanceState {}

/// Install the user's palette, typography and motion before the first window opens.
pub fn init(prefs: &AppearanceSettings, cx: &mut App) {
    cx.set_global(AppearanceState {
        prefs: prefs.clone(),
        system: Appearance::from_window(cx.window_appearance()),
        system_reduces_motion: seiton_platform::accessibility::system_reduces_motion(),
        window_active: true,
    });
    apply(cx);
}

/// The OS appearance as last reported.
pub fn system_appearance(cx: &App) -> Appearance {
    cx.try_global::<AppearanceState>()
        .map_or(Appearance::Dark, |s| s.system)
}

/// Whether the OS currently asks for reduced motion (for the settings hint).
pub fn system_reduces_motion(cx: &App) -> bool {
    cx.try_global::<AppearanceState>()
        .is_some_and(|s| s.system_reduces_motion)
}

/// Follow the window's OS appearance from now on.
pub fn observe_window(window: &mut Window, cx: &mut App) {
    set_system(Appearance::from_window(window.appearance()), cx);
    window
        .observe_window_appearance(|window, cx| {
            set_system(Appearance::from_window(window.appearance()), cx);
        })
        .detach();
}

fn set_system(system: Appearance, cx: &mut App) {
    let Some(state) = cx.try_global::<AppearanceState>() else {
        return;
    };
    if state.system != system {
        cx.global_mut::<AppearanceState>().system = system;
        apply(cx);
    }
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
    let prefs = state.update(cx, |s, cx| {
        f(&mut s.settings.appearance);
        if save {
            s.save_settings();
        }
        cx.notify();
        s.settings.appearance.clone()
    });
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
    let wanted = (
        resolve(state.prefs.color_scheme, state.system),
        accent(state.prefs.accent, &state.prefs.accent_custom),
        surface(state.prefs.surface),
        tint(state.prefs.background_tint, &state.prefs.tint_custom),
    );
    let typography = Typography::new(&state.prefs.font_family, f32::from(state.prefs.font_size()));
    let mut changed = false;
    let current = cx
        .try_global::<Theme>()
        .map(|t| (t.appearance, t.accent_color, t.surface_style, t.tint));
    if current != Some(wanted) {
        let old_surface = current.map(|c| c.2);
        Theme::new(wanted.0, wanted.1, wanted.2, wanted.3).install(cx);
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
    fn system_scheme_follows_the_os_and_pinned_ignores_it() {
        for os in [Appearance::Light, Appearance::Dark] {
            assert_eq!(resolve(ColorScheme::System, os), os);
            assert_eq!(resolve(ColorScheme::Light, os), Appearance::Light);
            assert_eq!(resolve(ColorScheme::Dark, os), Appearance::Dark);
        }
    }

    #[test]
    fn toggle_flips_what_is_shown() {
        assert_eq!(toggled(Appearance::Dark), ColorScheme::Light);
        assert_eq!(toggled(Appearance::Light), ColorScheme::Dark);
    }

    #[test]
    fn every_preset_maps_to_a_distinct_accent() {
        let presets = [
            AccentPreset::Zeron,
            AccentPreset::Orange,
            AccentPreset::Amber,
            AccentPreset::Green,
            AccentPreset::Cyan,
            AccentPreset::Blue,
            AccentPreset::Pink,
        ];
        let mapped: Vec<AccentColor> = presets.iter().map(|p| accent(*p, "")).collect();
        assert_eq!(mapped, AccentColor::ALL);
        assert_eq!(
            accent(AccentPreset::Custom, "#123456"),
            AccentColor::Custom(0x123456)
        );
        assert_eq!(accent(AccentPreset::Custom, "nope"), AccentColor::Zeron);
    }

    #[test]
    fn every_background_tint_maps_to_its_theme_tint() {
        let tints = [
            BackgroundTint::Paper,
            BackgroundTint::Grey,
            BackgroundTint::Indigo,
            BackgroundTint::Orange,
            BackgroundTint::Amber,
            BackgroundTint::Green,
            BackgroundTint::Cyan,
            BackgroundTint::Blue,
            BackgroundTint::Pink,
            BackgroundTint::Crimson,
        ];
        let mapped: Vec<Tint> = tints.iter().map(|t| tint(*t, "")).collect();
        assert_eq!(mapped, Tint::ALL);
        assert_eq!(tint(BackgroundTint::default(), ""), Tint::default());
        assert_eq!(
            tint(BackgroundTint::Custom, "#3a0a10"),
            Tint::Custom(0x3a0a10)
        );
        assert_eq!(tint(BackgroundTint::Custom, ""), Tint::Paper);
    }
}
