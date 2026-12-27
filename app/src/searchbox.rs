//! The page filter field (NAV-05: remembered text per page, placeholder, clear; UX.md N4 moved
//! it from the titlebar into the page toolbars) and power-user shortcuts (NAV-08: Alt+1..9
//! library folders, Ctrl+Tab status tabs).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, Context, Div, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_base::input::InputState;
use seiton_core::ListGroup;
use seiton_core::query::AnimeQuery;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::Theme;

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
        Page::Schedule => "Filter the schedule",
        _ => "Search AniList",
    }
}

/// Pages that draw the filter field in their toolbar (UX.md N4). Ctrl+F focuses it there and
/// opens the palette everywhere else.
pub fn has_filter_field(page: Page) -> bool {
    matches!(page, Page::AnimeList(_) | Page::Schedule | Page::Browse)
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
        self.search_text_typed(cx);
    }

    /// Ctrl+F / F3: the page's filter field where there is one, else the palette (UX.md N4).
    pub(crate) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if has_filter_field(self.state.read(cx).page()) {
            self.search.update(cx, |i, cx| i.focus(window, cx));
        } else if !self.palette_open() {
            self.toggle_palette(window, cx);
        }
    }

    /// Search AniList (or this computer, `local`) for `text` from anywhere: Browse's box
    /// takes the text, and the page opens if it isn't shown (NAV-05, UX.md N4).
    pub(crate) fn search_for(
        &mut self,
        text: String,
        local: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.read(cx).page() == Page::Browse {
            self.search.update(cx, |i, cx| {
                if i.value() != text {
                    i.set_value(text.clone(), window, cx);
                }
            });
        } else {
            self.page_texts.set(Page::Browse, text.clone());
            self.state.update(cx, |s, cx| s.navigate(Page::Browse, cx));
        }
        self.collections
            .update(cx, |p, cx| p.search_now(text, local, cx));
    }

    /// Open Browse with one filter over all seasons (the anime page's genre and tag chips).
    pub(crate) fn browse_all(
        &mut self,
        filter: impl FnOnce(&mut AnimeQuery),
        cx: &mut Context<Self>,
    ) {
        self.page_texts.set(Page::Browse, String::new());
        self.collections
            .update(cx, |p, cx| p.browse_all(filter, cx));
        self.state.update(cx, |s, cx| s.navigate(Page::Browse, cx));
    }

    fn open_library_folder(&mut self, n: usize, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            match library_folder(&s.settings.library.folders, n).map(Path::to_path_buf) {
                Some(path) => {
                    if let Err(e) = seiton_platform::shell::open_path(&path) {
                        s.flash(format!("Could not open {}: {e}", path.display()), true);
                    }
                }
                None => s.flash(format!("No library folder {n}"), false),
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
}

/// The page's filter field (UX.md N4) for the views drawing the shared search box `search`, in
/// the toolbar of the pages [`has_filter_field`] names (the collection pages #302, the
/// Schedule #299). `clear` empties it (the x shown while it has text).
pub(crate) fn filter_field<V: 'static>(
    theme: &Theme,
    search: &Entity<InputState>,
    width: f32,
    clear: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    div()
        .id("page-filter")
        .flex_none()
        .w(px(width))
        .child(
            seiton_ui::input::search_field(theme, search)
                .children(search_clear_button(theme, search, clear, cx)),
        )
        .into_any_element()
}

/// The clear button inside the search field, shown while it has text.
fn search_clear_button<V: 'static>(
    theme: &Theme,
    search: &Entity<InputState>,
    clear: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Option<Stateful<Div>> {
    (!search.read(cx).value().is_empty()).then(|| {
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
            .on_click(cx.listener(move |this, _, window, cx| clear(this, window, cx)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        t.set(Page::Browse, "frieren".into());
        assert_eq!(t.switch(Some(Page::Schedule), Page::Browse, "x"), "frieren");
    }

    #[test]
    fn placeholders_depend_on_the_page() {
        assert_eq!(
            placeholder(Page::AnimeList(ListGroup::Dropped.into())),
            "Filter this list"
        );
        assert_eq!(placeholder(Page::Schedule), "Filter the schedule");
        assert_eq!(placeholder(Page::Browse), "Search AniList");
        assert!(has_filter_field(Page::Browse));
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
}
