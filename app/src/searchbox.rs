//! The page filter field (NAV-05: remembered text per page, placeholder, clear; UX.md N4 moved
//! it from the titlebar into the page toolbars), power-user
//! shortcuts (NAV-08: Alt+1..9 library folders, Ctrl+Tab status tabs) and the AniList
//! profile links (NAV-11).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, Context, Div, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_core::ListGroup;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{float, menu_heading, menu_row, popover_card};
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use crate::actions::*;
use crate::nav::{ListTab, Page};
use crate::shell::Shell;

/// The page whose text a page shares: every status tab of the Anime List shares one.
fn slot(page: Page) -> Page {
    match page {
        Page::AnimeList(_) => Page::AnimeList(ListGroup::Watching.into()),
        Page::Anime(_) => Page::Anime(seiton_core::AnimeId(0)),
        p => p,
    }
}

/// Search box text remembered per page (NAV-05).
#[derive(Debug, Default)]
pub struct PageTexts {
    texts: HashMap<Page, String>,
}

impl PageTexts {
    /// Leaving `from` with `current` in the box for `to`: remember `current` for `from` and
    /// return what `to` had.
    pub fn switch(&mut self, from: Option<Page>, to: Page, current: &str) -> String {
        if let Some(from) = from {
            self.texts.insert(slot(from), current.to_string());
        }
        self.texts.get(&slot(to)).cloned().unwrap_or_default()
    }

    pub fn set(&mut self, page: Page, text: String) {
        self.texts.insert(slot(page), text);
    }
}

/// Placeholder of the page's filter field (NAV-05). The field lives in the page's toolbar and
/// does one thing there; the titlebar box is the stable "Search or jump" launcher (UX.md N4).
pub fn placeholder(page: Page) -> &'static str {
    match page {
        Page::AnimeList(_) => "Filter this list",
        Page::Seasons => "Filter this season",
        Page::Schedule => "Filter the schedule",
        _ => "Search AniList",
    }
}

/// Pages that draw the filter field in their toolbar (UX.md N4). Ctrl+F focuses it there and
/// opens the palette everywhere else.
pub fn has_filter_field(page: Page) -> bool {
    matches!(
        page,
        Page::AnimeList(_) | Page::Seasons | Page::Schedule | Page::Search
    )
}

/// Searches kept for Search's empty state.
pub const RECENT_SEARCHES: usize = 6;

/// `text` becomes the newest recent search: trimmed, once (case-insensitively), at most
/// [`RECENT_SEARCHES`] kept. Empty text changes nothing.
pub fn remember_search(recent: &mut Vec<String>, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    recent.retain(|r| !r.eq_ignore_ascii_case(text));
    recent.insert(0, text.to_string());
    recent.truncate(RECENT_SEARCHES);
}

/// Ctrl+Tab / Ctrl+Shift+Tab through the Anime List tabs, All then the groups, wrapping (NAV-08).
pub fn cycle_tab(tab: ListTab, forward: bool) -> ListTab {
    let all = ListTab::ALL;
    let i = tab.index();
    let n = all.len();
    all[if forward {
        (i + 1) % n
    } else {
        (i + n - 1) % n
    }]
}

/// Library folder `n` (1-based) for Alt+N (NAV-08).
pub fn library_folder(folders: &[PathBuf], n: usize) -> Option<&Path> {
    n.checked_sub(1)
        .and_then(|i| folders.get(i))
        .map(PathBuf::as_path)
}

/// Whose AniList profile the links open: the logged-in viewer, else the public username.
pub fn profile_name(viewer: Option<&str>, username: &str) -> Option<String> {
    viewer
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .or_else(|| Some(username.trim()).filter(|n| !n.is_empty()))
        .map(str::to_owned)
}

/// AniList profile page (NAV-11).
pub fn profile_url(name: &str) -> String {
    format!("https://anilist.co/user/{}/", encode(name))
}

/// AniList anime statistics page (NAV-11).
pub fn stats_url(name: &str) -> String {
    format!(
        "https://anilist.co/user/{}/stats/anime/overview",
        encode(name)
    )
}

/// Percent-encode everything but unreserved URL characters.
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl Shell {
    /// A page change: remember the box text for the old page, restore the new page's text and
    /// placeholder (NAV-05).
    pub(crate) fn swap_search_text(
        &mut self,
        prev: Option<Page>,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.search.read(cx).value().to_string();
        let next = self.page_texts.switch(prev, page, &current);
        self.search.update(cx, |i, cx| {
            if next != current {
                i.set_value(next.clone(), window, cx);
            }
            i.set_placeholder(placeholder(page), window, cx);
        });
        self.filter = next.to_lowercase().into();
    }

    /// Esc / the clear button: empty the box and the filter it drives (NAV-05).
    pub(crate) fn clear_search_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |i, cx| i.set_value("", window, cx));
        self.filter = SharedString::default();
        cx.notify();
    }

    /// The page's filter field (UX.md N4): the shared search box, drawn in the toolbar of the
    /// pages [`has_filter_field`] names. On Search it carries the Enter / Ctrl+Enter hints.
    pub(crate) fn page_filter_field(
        &self,
        theme: &Theme,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on_search = self.state.read(cx).page() == Page::Search;
        filter_field(
            theme,
            &self.search,
            on_search,
            width,
            |this: &mut Self, window, cx| {
                this.clear_search_box(window, cx);
                this.search.update(cx, |i, cx| i.focus(window, cx));
            },
            cx,
        )
    }

    /// Ctrl+F / F3: the page's filter field where there is one, else the palette (UX.md N4).
    pub(crate) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if has_filter_field(self.state.read(cx).page()) {
            self.search.update(cx, |i, cx| i.focus(window, cx));
        } else if !self.palette_open() {
            self.toggle_palette(window, cx);
        }
    }

    /// Search AniList (or this computer, `local`) for `text` from anywhere: the Search page's
    /// box takes the text, and the page opens if it isn't shown (NAV-05, UX.md N4).
    pub(crate) fn search_for(
        &mut self,
        text: String,
        local: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.read(cx).page() == Page::Search {
            self.search
                .update(cx, |i, cx| i.set_value(text.clone(), window, cx));
        } else {
            self.page_texts.set(Page::Search, text.clone());
            self.state.update(cx, |s, cx| s.navigate(Page::Search, cx));
        }
        if local {
            self.run_local_search(text, cx);
        } else {
            self.run_search(text, cx);
        }
    }

    fn open_library_folder(&mut self, n: usize, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            match library_folder(&s.settings.library.folders, n).map(Path::to_path_buf) {
                Some(path) => {
                    if let Err(e) = seiton_platform::shell::open_path(&path) {
                        s.flash(format!("Could not open {}: {e}", path.display()), true);
                    }
                }
                None => s.flash(format!("There is no library folder {n}."), false),
            }
            cx.notify();
        });
    }

    fn cycle_list_tab(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            if let Page::AnimeList(g) = s.page() {
                s.navigate(Page::AnimeList(cycle_tab(g, forward)), cx);
            }
        });
    }

    /// NAV-08 action handlers on the shell root.
    pub(crate) fn with_nav_shortcuts(el: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        el.on_action(
            cx.listener(|this, _: &OpenLibraryFolder1, _, cx| this.open_library_folder(1, cx)),
        )
        .on_action(
            cx.listener(|this, _: &OpenLibraryFolder2, _, cx| this.open_library_folder(2, cx)),
        )
        .on_action(
            cx.listener(|this, _: &OpenLibraryFolder3, _, cx| this.open_library_folder(3, cx)),
        )
        .on_action(
            cx.listener(|this, _: &OpenLibraryFolder4, _, cx| this.open_library_folder(4, cx)),
        )
        .on_action(
            cx.listener(|this, _: &OpenLibraryFolder5, _, cx| this.open_library_folder(5, cx)),
        )
        .on_action(
            cx.listener(|this, _: &OpenLibraryFolder6, _, cx| this.open_library_folder(6, cx)),
        )
        .on_action(
            cx.listener(|this, _: &OpenLibraryFolder7, _, cx| this.open_library_folder(7, cx)),
        )
        .on_action(
            cx.listener(|this, _: &OpenLibraryFolder8, _, cx| this.open_library_folder(8, cx)),
        )
        .on_action(
            cx.listener(|this, _: &OpenLibraryFolder9, _, cx| this.open_library_folder(9, cx)),
        )
        .on_action(cx.listener(|this, _: &NextListTab, _, cx| this.cycle_list_tab(true, cx)))
        .on_action(cx.listener(|this, _: &PrevListTab, _, cx| this.cycle_list_tab(false, cx)))
    }

    /// Titlebar profile button with the "Go to my profile / stats" AniList links (NAV-11).
    pub(crate) fn render_profile_button(
        &mut self,
        theme: &Theme,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) -> Div {
        const KEY: &str = "profile";
        let open = self.select_open == Some(KEY);
        let name = {
            let s = self.state.read(cx);
            profile_name(
                s.viewer.as_ref().map(|v| v.name.as_str()),
                &s.settings.account.username,
            )
        };
        let menu: Option<AnyElement> = open.then(|| {
            let row = |id: &'static str, glyph: Icon, label: SharedString| {
                menu_row(theme, false)
                    .id(id)
                    .child(icon(glyph).size(px(14.0)).text_color(theme.text_muted))
                    .child(label)
            };
            let mut card = popover_card(theme).w(px(220.0));
            match name.clone() {
                Some(name) => {
                    let (profile, stats) = (profile_url(&name), stats_url(&name));
                    card = card
                        .child(menu_heading(theme, &name))
                        .child(
                            row("profile-open", Icon::ArrowRight, "Go to my profile".into())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_open = None;
                                    cx.open_url(&profile);
                                    cx.notify();
                                })),
                        )
                        .child(
                            row("profile-stats", Icon::Star, "Go to my stats".into()).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.select_open = None;
                                    cx.open_url(&stats);
                                    cx.notify();
                                }),
                            ),
                        );
                }
                None => {
                    card = card.child(
                        row(
                            "profile-settings",
                            Icon::Settings,
                            "Log in or set a username".into(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.select_open = None;
                            this.state
                                .update(cx, |s, cx| s.navigate(Page::Settings, cx));
                        })),
                    );
                }
            }
            float("profile-menu-in", card, 36.0, Shell::dismiss_select(cx))
        });
        div()
            .relative()
            .pt(px(layout::TITLEBAR_TOP_PAD))
            .pr(px(6.0))
            .child(
                crate::chrome::titlebar_button(
                    theme,
                    Icon::User,
                    true,
                    "titlebar-profile",
                    window,
                    cx,
                )
                // Like the Menu button: lit while its menu is open, no tooltip over the menu.
                .when(open, |el| el.bg(theme.selected_bg()))
                .when(!open, |el| el.tooltip(text_tooltip("AniList profile")))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.select_open = if this.select_open == Some(KEY) {
                        None
                    } else {
                        Some(KEY)
                    };
                    cx.notify();
                })),
            )
            .children(menu)
    }
}

/// The page's filter field for any view drawing the shared search box `search` (the Shell,
/// the collection page entity #302). `clear` empties it (the x shown while it has text).
pub(crate) fn filter_field<V: 'static>(
    theme: &Theme,
    search: &Entity<InputState>,
    on_search: bool,
    width: f32,
    clear: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    let frame = if on_search {
        // Search's field is the page's main control: taller, and it says where Enter
        // and Ctrl+Enter search.
        seiton_ui::input::search_field_large(theme, search)
            .child(search_clear_button(theme, search, clear, cx))
            .child(search_key_hints(theme))
    } else {
        seiton_ui::input::search_field(theme, search)
            .child(search_clear_button(theme, search, clear, cx))
    };
    div()
        .id("page-filter")
        .flex_none()
        .map(|el| {
            if on_search {
                el.w_full().max_w(px(width))
            } else {
                el.w(px(width))
            }
        })
        .child(frame)
        .into_any_element()
}

/// The clear button inside the search field, shown while it has text.
fn search_clear_button<V: 'static>(
    theme: &Theme,
    search: &Entity<InputState>,
    clear: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Div {
    div().when(!search.read(cx).value().is_empty(), |el| {
        el.child(
            div()
                .id("titlebar-search-clear")
                .flex_none()
                .cursor_pointer()
                .child(
                    icon(Icon::CloseCircle)
                        .size(px(14.0))
                        .text_color(theme.text_faint),
                )
                .hover(|s| s.opacity(0.8))
                .tooltip(text_tooltip("Clear (Esc)"))
                .on_click(cx.listener(move |this, _, window, cx| clear(this, window, cx))),
        )
    })
}

/// SRCH-05 on the Search page: which key searches where, inside the search box.
fn search_key_hints(theme: &Theme) -> Div {
    let hint = |keys: &[&str], label: &'static str| {
        let parts: Vec<String> = keys.iter().map(|k| k.to_string()).collect();
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(seiton_ui::palette::key_combo(theme, &parts))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_TINY))
                    .text_color(theme.text_faint)
                    .child(label),
            )
    };
    div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .pl(px(10.0))
        .ml(px(2.0))
        .border_l_1()
        .border_color(theme.hairline(0.08))
        .child(hint(&["Enter"], "AniList"))
        .child(hint(&["Ctrl", "Enter"], "This computer"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_searches_are_newest_first_without_repeats() {
        let mut recent = Vec::new();
        for q in [
            "frieren", "  ", "dandadan", "Frieren", "a", "b", "c", "d", "e",
        ] {
            remember_search(&mut recent, q);
        }
        assert_eq!(recent, ["e", "d", "c", "b", "a", "Frieren"]);
    }

    #[test]
    fn text_is_remembered_per_page_and_list_tabs_share_it() {
        let mut t = PageTexts::default();
        let list = Page::AnimeList(ListGroup::Watching.into());
        assert_eq!(t.switch(None, list, ""), "");
        // Typed "fri" on the list, go to Schedule.
        assert_eq!(t.switch(Some(list), Page::Schedule, "fri"), "");
        // Typed "mon" on Schedule, go to another list tab: the list's text comes back.
        assert_eq!(
            t.switch(
                Some(Page::Schedule),
                Page::AnimeList(ListGroup::Paused.into()),
                "mon"
            ),
            "fri"
        );
        assert_eq!(
            t.switch(
                Some(Page::AnimeList(ListGroup::Paused.into())),
                Page::Schedule,
                ""
            ),
            "mon"
        );
        t.set(Page::Search, "frieren".into());
        assert_eq!(t.switch(Some(Page::Schedule), Page::Search, "x"), "frieren");
    }

    #[test]
    fn placeholders_depend_on_the_page() {
        assert_eq!(
            placeholder(Page::AnimeList(ListGroup::Dropped.into())),
            "Filter this list"
        );
        assert_eq!(placeholder(Page::Schedule), "Filter the schedule");
        assert_eq!(placeholder(Page::Search), "Search AniList");
        // Short enough that the Search page's key hints never cover it.
        for page in [
            Page::AnimeList(ListGroup::Watching.into()),
            Page::Seasons,
            Page::Search,
        ] {
            assert!(placeholder(page).len() <= 20);
        }
        assert!(has_filter_field(Page::Seasons));
        assert!(!has_filter_field(Page::Home));
    }

    #[test]
    fn status_tabs_cycle_both_ways() {
        let tab = |g: ListGroup| ListTab::Group(g);
        assert_eq!(
            cycle_tab(tab(ListGroup::Watching), true),
            tab(ListGroup::Completed)
        );
        assert_eq!(cycle_tab(tab(ListGroup::Planning), true), ListTab::All);
        assert_eq!(cycle_tab(ListTab::All, true), tab(ListGroup::Watching));
        assert_eq!(cycle_tab(ListTab::All, false), tab(ListGroup::Planning));
    }

    #[test]
    fn library_folders_are_one_based() {
        let f = vec![PathBuf::from("a"), PathBuf::from("b")];
        assert_eq!(library_folder(&f, 1), Some(Path::new("a")));
        assert_eq!(library_folder(&f, 2), Some(Path::new("b")));
        assert_eq!(library_folder(&f, 3), None);
        assert_eq!(library_folder(&f, 0), None);
    }

    #[test]
    fn profile_links() {
        assert_eq!(profile_name(Some("Teun"), "other").as_deref(), Some("Teun"));
        assert_eq!(profile_name(None, " pub ").as_deref(), Some("pub"));
        assert_eq!(profile_name(Some(""), ""), None);
        assert_eq!(profile_url("Teun"), "https://anilist.co/user/Teun/");
        assert_eq!(
            stats_url("Teun"),
            "https://anilist.co/user/Teun/stats/anime/overview"
        );
        assert_eq!(profile_url("a b/c"), "https://anilist.co/user/a%20b%2Fc/");
    }
}
