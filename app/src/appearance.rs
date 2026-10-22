//! Appearance preferences applied live (UI-16..19, SET-APP-02): colour scheme
//! (System/Light/Dark), accent (preset or any colour), light and dark tints, dark depth,
//! frosted/opaque surfaces with their transparency and blur, the wallpaper, UI font and
//! base size, and reduced motion (System/On/Off, paused while the window is in the
//! background).
//!
//! The persisted choice lives in `settings.appearance`; this module keeps a global with
//! that choice plus what the OS last reported, turns it into a [`ThemeSpec`] and
//! re-installs the theme, typography and gpui's reduce-motion flag whenever either side
//! changes.

use std::path::PathBuf;

use gpui::{App, Entity, Global, Window};
use seiton_store::settings::{
    AccentPreset, AppearanceSettings, BackgroundTint, ColorScheme, CustomColor, ReducedMotion,
    SurfaceStyle,
};
use seiton_ui::motion::{ReduceMotion, resolve_reduced_motion};
use seiton_ui::theme::{
    Accent, AccentColor, Appearance, Surface, Theme, ThemeSpec, Tint, TintColor,
};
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

/// The theme recipe for these preferences. `wallpaper`: the wallpaper image has loaded.
pub fn spec(prefs: &AppearanceSettings, system: Appearance, wallpaper: bool) -> ThemeSpec {
    ThemeSpec {
        appearance: resolve(prefs.color_scheme, system),
        accent: accent(prefs.accent, prefs.custom_accent),
        light_tint: tint(prefs.background_tint, prefs.custom_light_tint),
        dark_tint: tint(prefs.dark_tint, prefs.custom_dark_tint),
        dark_depth: prefs.dark_depth(),
        surface: surface(prefs.surface),
        see_through: prefs.see_through(),
        blur: prefs.frost_blur(),
        wallpaper_dim: wallpaper.then(|| f32::from(prefs.wallpaper.dim.min(100)) / 100.0),
    }
}

/// The preset's palette accent; `None` for Custom.
pub fn accent_color(preset: AccentPreset) -> Option<AccentColor> {
    Some(match preset {
        AccentPreset::Zeron => AccentColor::Zeron,
        AccentPreset::Orange => AccentColor::Orange,
        AccentPreset::Amber => AccentColor::Amber,
        AccentPreset::Green => AccentColor::Green,
        AccentPreset::Cyan => AccentColor::Cyan,
        AccentPreset::Blue => AccentColor::Blue,
        AccentPreset::Pink => AccentColor::Pink,
        AccentPreset::Custom => return None,
    })
}

pub fn accent(preset: AccentPreset, custom: CustomColor) -> Accent {
    match accent_color(preset) {
        Some(color) => Accent::Preset(color),
        None => Accent::Custom {
            hue: f32::from(custom.hue()),
            vividness: custom.fraction(),
        },
    }
}

/// The preset's palette tint; `None` for Custom.
pub fn tint_preset(tint: BackgroundTint) -> Option<Tint> {
    Some(match tint {
        BackgroundTint::Paper => Tint::Paper,
        BackgroundTint::Grey => Tint::Grey,
        BackgroundTint::Indigo => Tint::Indigo,
        BackgroundTint::Orange => Tint::Orange,
        BackgroundTint::Amber => Tint::Amber,
        BackgroundTint::Green => Tint::Green,
        BackgroundTint::Cyan => Tint::Cyan,
        BackgroundTint::Blue => Tint::Blue,
        BackgroundTint::Pink => Tint::Pink,
        BackgroundTint::Custom => return None,
    })
}

pub fn tint(tint: BackgroundTint, custom: CustomColor) -> TintColor {
    match tint_preset(tint) {
        Some(preset) => preset.color(),
        None => TintColor {
            hue: f32::from(custom.hue()),
            strength: custom.fraction(),
        },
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
    /// Where the wallpaper copy lives (`DataDirs::wallpaper_dir`).
    wallpaper_dir: PathBuf,
}

impl Global for AppearanceState {}

/// Install the user's palette, typography and motion before the first window opens.
pub fn init(prefs: &AppearanceSettings, wallpaper_dir: PathBuf, cx: &mut App) {
    cx.set_global(AppearanceState {
        prefs: prefs.clone(),
        system: Appearance::from_window(cx.window_appearance()),
        system_reduces_motion: seiton_platform::accessibility::system_reduces_motion(),
        window_active: true,
        wallpaper_dir,
    });
    apply(cx, true);
}

/// The wallpaper directory (for importing a new image).
pub fn wallpaper_dir(cx: &App) -> Option<PathBuf> {
    cx.try_global::<AppearanceState>()
        .map(|s| s.wallpaper_dir.clone())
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
        apply(cx, false);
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
    change(state, cx, f, true);
}

/// Change the preferences and apply them live without saving (a slider being dragged);
/// [`update`] persists them when it is let go. The wallpaper is not
/// re-decoded until then either.
pub fn preview(state: &Entity<AppState>, cx: &mut App, f: impl FnOnce(&mut AppearanceSettings)) {
    change(state, cx, f, false);
}

fn change(
    state: &Entity<AppState>,
    cx: &mut App,
    f: impl FnOnce(&mut AppearanceSettings),
    save: bool,
) {
    let prefs = state.update(cx, |s, cx| {
        f(&mut s.settings.appearance);
        if save {
            s.save_settings();
        }
        cx.notify();
        s.settings.appearance.clone()
    });
    if !cx.has_global::<AppearanceState>() {
        return;
    }
    let same = cx.global::<AppearanceState>().prefs == prefs;
    cx.global_mut::<AppearanceState>().prefs = prefs;
    if !same || save {
        apply(cx, save);
    }
}

/// Re-apply the theme after something outside the preferences changed (the wallpaper
/// image landed or went away).
pub fn refresh(cx: &mut App) {
    apply(cx, false);
    cx.refresh_windows();
}

/// Install the theme, typography and motion for the current preferences. With
/// `sync_wallpaper` the wallpaper is (re)loaded too if its file or blur changed.
fn apply(cx: &mut App, sync_wallpaper: bool) {
    let Some(state) = cx.try_global::<AppearanceState>() else {
        return;
    };
    let wanted = spec(
        &state.prefs,
        state.system,
        crate::wallpaper::is_loaded(cx) && !state.prefs.wallpaper.file.is_empty(),
    );
    let typography = Typography::new(&state.prefs.font_family, f32::from(state.prefs.font_size()));
    let wallpaper =
        sync_wallpaper.then(|| (state.prefs.wallpaper.clone(), state.wallpaper_dir.clone()));
    let mut changed = false;
    let current = cx
        .try_global::<Theme>()
        .map(|t| (t.spec, t.window_background()));
    if current.map(|c| c.0) != Some(wanted) {
        let theme = Theme::from_spec(wanted);
        let background = theme.window_background();
        theme.install(cx);
        if current.map(|c| c.1) != Some(background) {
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
    if let Some((prefs, dir)) = wallpaper {
        crate::wallpaper::sync(&prefs, &dir, cx);
    }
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
        let mapped: Vec<AccentColor> = presets.iter().filter_map(|p| accent_color(*p)).collect();
        assert_eq!(mapped, AccentColor::ALL);
        let custom = CustomColor {
            hue: 120,
            strength: 40,
        };
        assert_eq!(
            accent(AccentPreset::Custom, custom),
            Accent::Custom {
                hue: 120.0,
                vividness: 0.4
            }
        );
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
        ];
        let mapped: Vec<Tint> = tints.iter().filter_map(|t| tint_preset(*t)).collect();
        assert_eq!(mapped, Tint::ALL);
        assert_eq!(
            tint_preset(BackgroundTint::default()),
            Some(Tint::default())
        );
        assert_eq!(tint_preset(BackgroundTint::Custom), None);
    }

    #[test]
    fn default_preferences_are_the_default_theme() {
        let prefs = AppearanceSettings::default();
        assert_eq!(
            spec(&prefs, Appearance::Light, false),
            ThemeSpec::default(),
            "dark scheme ignores the OS"
        );
        // A wallpaper only counts once it has loaded.
        assert_eq!(spec(&prefs, Appearance::Dark, false).wallpaper_dim, None);
        assert!(spec(&prefs, Appearance::Dark, true).wallpaper_dim.is_some());
    }
}
