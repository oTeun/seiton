//! gpui actions and their default keybindings (NAV-03, NAV-05, NAV-07, LIST-06/07/09, UI-20).
//! Users remap them in Settings > Shortcuts (UI-21, `keymap.rs`), which reads these defaults.

use gpui::{App, KeyBinding, NoAction, actions};

actions!(
    seiton,
    [
        GoBack,
        GoForward,
        ToggleSidebar,
        OpenSearch,
        OpenSettings,
        Quit,
        Synchronize,
        PlayNext,
        Refresh,
        ClearSearch,
        IncrementEpisode,
        DecrementEpisode,
        OpenDetails,
        RemoveSelected,
        OpenFolder,
        CopyTitle,
        SelectAll,
        Score0,
        Score1,
        Score2,
        Score3,
        Score4,
        Score5,
        Score6,
        Score7,
        Score8,
        Score9,
        OpenLibraryFolder1,
        OpenLibraryFolder2,
        OpenLibraryFolder3,
        OpenLibraryFolder4,
        OpenLibraryFolder5,
        OpenLibraryFolder6,
        OpenLibraryFolder7,
        OpenLibraryFolder8,
        OpenLibraryFolder9,
        NextListTab,
        PrevListTab,
        PlayRandom,
        PlayLastWatched,
        RenameFile,
        ToggleCommandPalette,
        OpenHelp,
        FocusNext,
        FocusPrev,
        FocusUp,
        FocusDown,
        FocusLeft,
        FocusRight,
        ExtendUp,
        ExtendDown,
        ExtendLeft,
        ExtendRight,
        ToggleSelected,
        OpenItemMenu,
    ]
);

actions!(
    seiton_player_ui,
    [
        PlayerTogglePause,
        PlayerSeekBack,
        PlayerSeekForward,
        PlayerVolumeUp,
        PlayerVolumeDown,
        PlayerToggleMute,
        PlayerToggleFullscreen,
        PlayerStop,
    ]
);

/// Key context the shell root sets so these bindings only fire inside it.
pub const SHELL_CONTEXT: &str = "Shell";

/// Key context set on the built-in player page (#408).
pub const PLAYER_CONTEXT: &str = "Player";

/// Key context of gpui-base's text input.
pub(crate) const INPUT_CONTEXT: &str = "Input";

/// The default keys. `secondary` is Cmd on macOS and Ctrl elsewhere. Bindings of a
/// focused text input take precedence (its context is deeper), so Enter/Delete/Ctrl+C keep
/// their editing meaning inside the search box.
///
/// Every action a user should reach needs a key here: the command palette and Settings >
/// Shortcuts list only bound actions (`keymap::init`).
fn default_bindings() -> Vec<KeyBinding> {
    let c = Some(SHELL_CONTEXT);
    vec![
        KeyBinding::new("alt-left", GoBack, c),
        KeyBinding::new("alt-right", GoForward, c),
        KeyBinding::new("secondary-b", ToggleSidebar, c),
        KeyBinding::new("secondary-f", OpenSearch, c),
        KeyBinding::new("f3", OpenSearch, c),
        KeyBinding::new("secondary-,", OpenSettings, c),
        KeyBinding::new("secondary-q", Quit, None),
        KeyBinding::new("secondary-s", Synchronize, c),
        KeyBinding::new("secondary-n", PlayNext, c),
        KeyBinding::new("f5", Refresh, c),
        KeyBinding::new("escape", ClearSearch, c),
        KeyBinding::new("secondary-=", IncrementEpisode, c),
        KeyBinding::new("secondary-+", IncrementEpisode, c),
        KeyBinding::new("secondary--", DecrementEpisode, c),
        KeyBinding::new("enter", OpenDetails, c),
        KeyBinding::new("delete", RemoveSelected, c),
        KeyBinding::new("secondary-o", OpenFolder, c),
        KeyBinding::new("secondary-c", CopyTitle, c),
        KeyBinding::new("secondary-a", SelectAll, c),
        KeyBinding::new("secondary-0", Score0, c),
        KeyBinding::new("secondary-1", Score1, c),
        KeyBinding::new("secondary-2", Score2, c),
        KeyBinding::new("secondary-3", Score3, c),
        KeyBinding::new("secondary-4", Score4, c),
        KeyBinding::new("secondary-5", Score5, c),
        KeyBinding::new("secondary-6", Score6, c),
        KeyBinding::new("secondary-7", Score7, c),
        KeyBinding::new("secondary-8", Score8, c),
        KeyBinding::new("secondary-9", Score9, c),
        // NAV-08: library folders and status tabs.
        KeyBinding::new("alt-1", OpenLibraryFolder1, c),
        KeyBinding::new("alt-2", OpenLibraryFolder2, c),
        KeyBinding::new("alt-3", OpenLibraryFolder3, c),
        KeyBinding::new("alt-4", OpenLibraryFolder4, c),
        KeyBinding::new("alt-5", OpenLibraryFolder5, c),
        KeyBinding::new("alt-6", OpenLibraryFolder6, c),
        KeyBinding::new("alt-7", OpenLibraryFolder7, c),
        KeyBinding::new("alt-8", OpenLibraryFolder8, c),
        KeyBinding::new("alt-9", OpenLibraryFolder9, c),
        KeyBinding::new("ctrl-tab", NextListTab, c),
        KeyBinding::new("ctrl-shift-tab", PrevListTab, c),
        // LIBR-06 / NAV-07: play a random anime or the next of the last watched; LIBR-08:
        // rename the selected library file.
        KeyBinding::new("secondary-r", PlayRandom, c),
        KeyBinding::new("secondary-shift-r", PlayLastWatched, c),
        KeyBinding::new("f2", RenameFile, c),
        KeyBinding::new("secondary-k", ToggleCommandPalette, c),
        // NAV-07: F1 opens the help (the README on GitHub).
        KeyBinding::new("f1", OpenHelp, c),
        // Issue #14: move between controls; kept inside an open dialog or menu.
        KeyBinding::new("tab", FocusNext, c),
        KeyBinding::new("shift-tab", FocusPrev, c),
        // Issue #104: arrows move the focused anime, Shift extends the selection, Space
        // toggles it and Shift+F10 / the menu key open its context menu.
        KeyBinding::new("up", FocusUp, c),
        KeyBinding::new("down", FocusDown, c),
        KeyBinding::new("left", FocusLeft, c),
        KeyBinding::new("right", FocusRight, c),
        KeyBinding::new("shift-up", ExtendUp, c),
        KeyBinding::new("shift-down", ExtendDown, c),
        KeyBinding::new("shift-left", ExtendLeft, c),
        KeyBinding::new("shift-right", ExtendRight, c),
        KeyBinding::new("space", ToggleSelected, c),
        KeyBinding::new("shift-f10", OpenItemMenu, c),
        KeyBinding::new("menu", OpenItemMenu, c),
    ]
}

/// Bind [`default_bindings`], plus the keys that keep their own meaning in some contexts.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(default_bindings());
    // Typed spaces stay text in an input and press a focused control; arrows keep moving
    // inside open menus and dialogs. Text inputs bind their own arrows already.
    let mut shadows = vec![
        KeyBinding::new("space", NoAction, Some(INPUT_CONTEXT)),
        KeyBinding::new("space", NoAction, Some(seiton_ui::focus::CONTROL)),
        // Built-in player contextual keys (#408, #413): Q and F work anywhere except inside a text
        // input, and Space too while the player is in the bar (`Shell::space`); the rest apply on
        // the unified Now Playing surface.
        KeyBinding::new("q", PlayerStop, Some(SHELL_CONTEXT)),
        KeyBinding::new("q", NoAction, Some(INPUT_CONTEXT)),
        KeyBinding::new("f", PlayerToggleFullscreen, Some(SHELL_CONTEXT)),
        KeyBinding::new("f", NoAction, Some(INPUT_CONTEXT)),
        KeyBinding::new("space", PlayerTogglePause, Some(PLAYER_CONTEXT)),
        KeyBinding::new("left", PlayerSeekBack, Some(PLAYER_CONTEXT)),
        KeyBinding::new("right", PlayerSeekForward, Some(PLAYER_CONTEXT)),
        KeyBinding::new("up", PlayerVolumeUp, Some(PLAYER_CONTEXT)),
        KeyBinding::new("down", PlayerVolumeDown, Some(PLAYER_CONTEXT)),
        KeyBinding::new("m", PlayerToggleMute, Some(PLAYER_CONTEXT)),
        KeyBinding::new("f", PlayerToggleFullscreen, Some(PLAYER_CONTEXT)),
        KeyBinding::new("q", PlayerStop, Some(PLAYER_CONTEXT)),
    ];
    for scope in [seiton_ui::focus::MENU, seiton_ui::focus::DIALOG] {
        for key in [
            "up",
            "down",
            "left",
            "right",
            "shift-up",
            "shift-down",
            "shift-left",
            "shift-right",
            "space",
        ] {
            shadows.push(KeyBinding::new(key, NoAction, Some(scope)));
        }
    }
    cx.bind_keys(shadows);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::MenuItem;

    /// The menu bar is macOS only; elsewhere its actions are reached by key, the palette and
    /// Settings > Shortcuts, which all need a default key (#303).
    #[test]
    fn menu_bar_actions_have_a_default_key() {
        let bindings = default_bindings();
        for menu in crate::app_menu::menus() {
            for item in menu.items {
                if let MenuItem::Action { action, .. } = item {
                    assert!(
                        bindings.iter().any(|b| b.action().name() == action.name()),
                        "{} has no default key",
                        action.name()
                    );
                }
            }
        }
    }

    #[test]
    fn default_keys_do_not_clash() {
        let mut seen = std::collections::HashMap::new();
        for b in default_bindings() {
            let keys: Vec<String> = b.keystrokes().iter().map(|k| k.inner().unparse()).collect();
            let name = b.action().name();
            if let Some(other) = seen.insert(keys.clone(), name) {
                panic!("{keys:?} is bound to {other} and {name}");
            }
        }
    }
}
