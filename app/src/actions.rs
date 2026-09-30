//! gpui actions and their default keybindings (NAV-03, NAV-05).

use gpui::{App, KeyBinding, actions};

actions!(
    seiton,
    [
        GoBack,
        GoForward,
        ToggleSidebar,
        OpenSearch,
        OpenSettings,
        Quit,
    ]
);

/// Key context the shell root sets so these bindings only fire inside it.
pub const SHELL_CONTEXT: &str = "Shell";

/// Bind the default keys. `secondary` is Cmd on macOS and Ctrl elsewhere.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("alt-left", GoBack, Some(SHELL_CONTEXT)),
        KeyBinding::new("alt-right", GoForward, Some(SHELL_CONTEXT)),
        KeyBinding::new("secondary-b", ToggleSidebar, Some(SHELL_CONTEXT)),
        KeyBinding::new("secondary-f", OpenSearch, Some(SHELL_CONTEXT)),
        KeyBinding::new("secondary-,", OpenSettings, Some(SHELL_CONTEXT)),
        KeyBinding::new("secondary-q", Quit, None),
    ]);
}
