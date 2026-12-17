//! UI-22: native application menus on macOS (the v1 menubar's replacement there). Windows and
//! Linux use the titlebar main menu (NAV-04) instead; the menus are built on every platform so
//! they stay type-checked, but only installed on macOS.

use gpui::{App, Menu, MenuItem, SystemMenuType};

use crate::actions::*;

/// The menu bar: app menu, Go, Anime, View and Help. Text fields keep their own Cmd+X/C/V bindings.
pub fn menus() -> Vec<Menu> {
    vec![
        Menu::new("Seiton").items([
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::action("Synchronize with AniList", Synchronize),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Quit Seiton", Quit),
        ]),
        Menu::new("Go").items([
            MenuItem::action("Back", GoBack),
            MenuItem::action("Forward", GoForward),
            MenuItem::separator(),
            MenuItem::action("Search", OpenSearch),
            MenuItem::action("Command Palette", ToggleCommandPalette),
            MenuItem::action("Next List Tab", NextListTab),
            MenuItem::action("Previous List Tab", PrevListTab),
            MenuItem::separator(),
            MenuItem::action("Refresh", Refresh),
        ]),
        Menu::new("Anime").items([
            MenuItem::action("Play Next Episode", PlayNext),
            MenuItem::action("Play Random Anime", PlayRandom),
            MenuItem::action("Play Next of Last Watched", PlayLastWatched),
            MenuItem::separator(),
            MenuItem::action("Watched Next Episode", IncrementEpisode),
            MenuItem::action("Undo Last Episode", DecrementEpisode),
            MenuItem::separator(),
            MenuItem::action("Details", OpenDetails),
            MenuItem::action("Open Folder", OpenFolder),
            MenuItem::action("Remove from List", RemoveSelected),
        ]),
        Menu::new("View").items([MenuItem::action("Toggle Sidebar", ToggleSidebar)]),
        Menu::new("Help").items([MenuItem::action("Seiton Help", OpenHelp)]),
    ]
}

/// Install the menus on macOS; a no-op elsewhere.
pub fn init(cx: &mut App) {
    let menus = menus();
    if cfg!(target_os = "macos") {
        cx.set_menus(menus);
    }
}
