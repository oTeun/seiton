//! Page bodies, shared page widgets, the anime context menu and confirmation dialogs.

pub(crate) mod anime;
mod anime_episodes;
mod anime_item;
mod cards;
mod collection;
pub(crate) mod history;
pub(crate) mod home;
mod library;
mod library_browser;
mod library_match;
mod list;
mod list_actions;
mod list_library;
mod menu_items;
pub(crate) mod now_playing;
mod play_menu;
pub(crate) mod schedule;
mod search;
mod seasons;
mod selection;
pub(crate) mod settings;
pub(crate) mod statistics;
pub(crate) mod torrents;
mod up_next;

pub(crate) use anime_item::Step;
pub(crate) use collection::CollectionPage;

use std::collections::HashSet;

use gpui::{
    AnyElement, AppContext as _, Context, Div, ElementId, Entity, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, anchored, deferred, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_core::{AnimeId, ListGroup};
use seiton_ui::button::{btn_danger, btn_ghost, btn_primary};
use seiton_ui::dialog::{dialog_body, dialog_card, dialog_title};
use seiton_ui::frost::frosted;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{menu_heading, menu_row, menu_separator, popover_card};
use seiton_ui::page::page_header;
use seiton_ui::theme::{Theme, ink, layout};
use seiton_ui::typography::ui_size;

use crate::nav::Page;
use crate::shell::{Confirm, ContextMenu, Shell};
use crate::state::OrLog;

/// How many titles the bulk Remove confirmation names before "and N more" (MEDIA-03).
const REMOVE_TITLES_SHOWN: usize = 5;

/// Per-page UI state that is not shared through `AppState`.
pub struct PageState {
    /// Context menu submenus, the batch dialog and the external links editor (MEDIA-05..07,
    /// SET-APP-06).
    pub list: list_actions::ListUi,
    /// Library page file browser (LIBR-08).
    pub browser: library_browser::LibraryBrowser,
    /// Play submenu of the context menu and the now-playing candidate picker (LIBR-06, NP-12).
    pub play: play_menu::PlayMenuState,
    /// Selection, displayed order and keyboard focus of the Library (#104). The Anime List,
    /// Search and Seasons keep theirs in their own view, [`CollectionPage`] (#302).
    pub items: anime_item::Collections,
    /// Off-list anime being read for `AppState::off_list` (#125).
    pub anime_loading: HashSet<AnimeId>,
}

impl PageState {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        Self {
            list: list_actions::ListUi::new(window, cx),
            browser: Default::default(),
            play: Default::default(),
            items: Default::default(),
            anime_loading: HashSet::new(),
        }
    }
}

pub(crate) fn text_field<V: 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
    placeholder: &str,
) -> Entity<InputState> {
    let placeholder = placeholder.to_owned();
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
}

/// A grey icon and text for normal states such as offline or waiting to sync: being
/// offline is not an error, so this is never a warning (shared by the redesigned pages).
pub(crate) fn quiet_label(theme: &Theme, glyph: Icon, text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.text_muted)
        .child(icon(glyph).size(px(13.0)).text_color(theme.text_faint))
        .child(text.into())
}

/// Icon, headline and hint for a page with nothing to show.
pub(crate) fn empty_state(theme: &Theme, glyph: Icon, title: &str, hint: &str) -> Div {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .py(px(48.0))
        .child(
            div()
                .size(px(44.0))
                .rounded_full()
                .bg(ink(0.05))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(glyph).size(px(20.0)).text_color(theme.text_faint)),
        )
        .child(
            div()
                .text_size(ui_size(layout::TEXT_TITLE))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(SharedString::from(title.to_string())),
        )
        .when(!hint.is_empty(), |el| {
            el.child(
                div()
                    .max_w(px(480.0))
                    .text_center()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(hint.to_string())),
            )
        })
}

/// Twelve card shapes that pulse while a grid loads (MOTION.md 4.6).
pub(crate) fn card_skeleton(theme: &Theme, id: &'static str) -> gpui::AnyElement {
    use gpui::AnimationExt as _;
    let bar = |w: f32| {
        div()
            .w(px(w))
            .h(px(10.0))
            .rounded(px(layout::RADIUS_SM))
            .bg(ink(0.06))
    };
    let w = seiton_ui::anime::CARD_W;
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap_x(px(26.0))
        .gap_y(px(32.0))
        .children((0..12).map(|_| {
            div()
                .w(px(w))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .w(px(w))
                        .h(px(w * 1.5))
                        .rounded(px(layout::PANEL_RADIUS))
                        .bg(ink(0.06))
                        .border_1()
                        .border_color(theme.border),
                )
                .child(bar(w * 0.85))
                .child(bar(w * 0.55))
        }))
        .with_animation(
            id,
            gpui::Animation::new(std::time::Duration::from_millis(1600))
                .repeat()
                .with_easing(gpui::pulsating_between(0.5, 1.0)),
            |el, t| el.opacity(t),
        )
        .into_any_element()
}

/// A spinner with a muted label, for pages and sections waiting on the network.
pub(crate) fn loading_row(theme: &Theme, id: &'static str, label: &str) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .py(px(4.0))
        .text_size(ui_size(layout::TEXT_BODY))
        .text_color(theme.text_muted)
        .child(seiton_ui::loader::spinner(id, 14.0, theme.text_muted))
        .child(SharedString::from(label.to_string()))
}

/// Thin progress bar (LIST-05): unknown totals show a 0.8 ratio.
pub(crate) fn progress_bar(theme: &Theme, progress: u32, total: Option<u32>) -> Div {
    let ratio = match total {
        Some(t) if t > 0 => (progress as f32 / t as f32).min(1.0),
        _ if progress > 0 => 0.8,
        _ => 0.0,
    };
    div()
        .flex_1()
        .h(px(4.0))
        .rounded_full()
        .bg(ink(0.08))
        .child(
            div()
                .h_full()
                .w(gpui::relative(ratio))
                .rounded_full()
                .bg(theme.accent_strong),
        )
}

/// A page's title and subtitle above its body (the pages without their own header).
pub(crate) fn page_frame(
    _theme: &Theme,
    title: &'static str,
    subtitle: impl Into<SharedString>,
    body: impl gpui::IntoElement,
) -> Div {
    let subtitle: SharedString = subtitle.into();
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(if subtitle.is_empty() {
            page_header(title)
        } else {
            page_header(title).subtitle(subtitle)
        })
        .child(div().flex_1().min_h_0().child(body))
}

/// [`page_frame`] with right-aligned controls on the title row (#348).
pub(crate) fn page_frame_with_actions(
    _theme: &Theme,
    title: &'static str,
    subtitle: impl Into<SharedString>,
    actions: impl IntoIterator<Item = AnyElement>,
    body: impl gpui::IntoElement,
) -> Div {
    let subtitle: SharedString = subtitle.into();
    let mut header = if subtitle.is_empty() {
        page_header(title)
    } else {
        page_header(title).subtitle(subtitle)
    };
    for action in actions {
        header = header.action(action);
    }
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(header)
        .child(div().flex_1().min_h_0().child(body))
}

/// [`page_frame`] without a subtitle, its body in one scrolling column with the page gutter.
pub(crate) fn scrolled_page(
    theme: &Theme,
    title: &'static str,
    scroll: &gpui::ScrollHandle,
    body: Div,
) -> Div {
    page_frame(
        theme,
        title,
        "",
        seiton_ui::scroll::scroll_column(
            "page-scroll",
            scroll,
            div().px(px(layout::PAGE_GUTTER)).pb(px(24.0)).child(body),
        ),
    )
}

/// A section heading inside a page: sentence case, title size, full text colour.
pub(crate) fn section_title(theme: &Theme, title: &str) -> Div {
    div()
        .pt(px(6.0))
        .pb(px(4.0))
        .text_size(ui_size(layout::TEXT_TITLE))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text)
        .child(SharedString::from(title.to_string()))
}

impl Shell {
    /// Title row plus the body for the current page.
    pub(crate) fn render_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let page = self.state.read(cx).page();
        // The anime page is its own view (#301) with its own banner header, cached like
        // Torrents: hover and episode image loads redraw only the page.
        if let Page::Anime(_) = page {
            return self
                .anime
                .clone()
                .cached(gpui::StyleRefinement::default().size_full())
                .into_any_element();
        }
        // Settings draw their own page list and header (#36, redesign). Its own view (#300),
        // cached like Torrents: typing and hovers there do not draw the Shell's parts again.
        if page == Page::Settings {
            return self
                .settings
                .clone()
                .cached(gpui::StyleRefinement::default().size_full())
                .into_any_element();
        }
        // Home draws its own greeting. Its own view (#299), cached like Torrents.
        if page == Page::Home {
            return self.home_view(cx);
        }
        // The collection pages (#111): the Anime List, Search and Seasons are their own view
        // (#302), cached like Torrents.
        if self.shown_collection(cx).is_some() {
            return self.collection_view(cx);
        }
        // The schedule's title is the week it shows (AIR-01). Its own view (#299), cached like
        // Torrents.
        if page == Page::Schedule {
            return self.schedule_view(cx);
        }
        // Now Playing draws its own hero with the cover, playback and list update.
        if let Page::NowPlaying = page {
            return self.now_playing_view(cx);
        }
        // The Torrents page is its own view (#126), cached: it draws again only when it is
        // notified (its timers, input, `AppState`), not for every Shell redraw.
        if page == Page::Torrents {
            return self
                .torrents
                .clone()
                .cached(gpui::StyleRefinement::default().size_full())
                .into_any_element();
        }
        // The Library draws its own header with folder cards and views (LIBR-08).
        if page == Page::Library {
            return self.library_page(window, cx);
        }
        // History and Statistics are their own views (#299), cached like Torrents.
        let style = gpui::StyleRefinement::default().size_full();
        match page {
            Page::History => self.history.clone().cached(style).into_any_element(),
            Page::Statistics => self.statistics.clone().cached(style).into_any_element(),
            Page::Home
            | Page::Torrents
            | Page::Anime(_)
            | Page::Library
            | Page::NowPlaying
            | Page::Schedule
            | Page::Search
            | Page::Seasons
            | Page::Settings
            | Page::AnimeList(_) => {
                unreachable!("drawn above")
            }
        }
    }

    /// Work to do when a page is shown (lazy loads, cache refreshes).
    pub(crate) fn on_page_changed(
        &mut self,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Overlays belong to the page they opened on. Otherwise Esc closes one that is no
        // longer drawn instead of clearing the new page's search.
        self.collections.update(cx, |p, cx| p.page_changed(cx));
        self.pages.browser.menu = None;
        self.pages.browser.matching = None;
        self.close_settings_overlays(cx);
        self.schedule.update(cx, |p, cx| p.close_overlays(cx));
        self.pages.list.batch = None;
        self.history.update(cx, |p, cx| p.close_select(cx));
        self.torrents.update(cx, |t, cx| {
            t.ui.close_overlays();
            cx.notify();
        });
        self.anime.update(cx, |a, cx| a.close_overlays(cx));
        // Selection lives per collection and goes with the page (#104).
        self.pages.items.clear_all();
        if page != Page::Settings {
            self.leave_settings_fields(window, cx);
        }
        if page != Page::Torrents {
            self.torrents
                .update(cx, |t, cx| t.release_feed_focus(window, cx));
        }
        // Episode stills and thumbnails not started yet are for a page no longer shown.
        self.state.update(cx, |s, cx| {
            s.cancel_episode_images();
            s.recheck_shown_folders(cx);
        });
        match page {
            // Posters load lazily as cards are drawn; retry the ones that failed before.
            Page::AnimeList(_) => self.state.update(cx, |s, _| s.posters.forget_missing()),
            Page::Home => self.load_home(cx),
            Page::Schedule => self.schedule.update(cx, |p, cx| p.opened(cx)),
            Page::Seasons => self.load_season(false, cx),
            Page::Statistics => self.statistics.update(cx, |p, cx| p.measure(cx)),
            Page::History => {}
            Page::Search => self.search_page_opened(window, cx),
            Page::Library | Page::NowPlaying => {}
            Page::Torrents => self.torrents.update(cx, |t, cx| t.torrents_page_opened(cx)),
            Page::Anime(id) => self.anime_page_opened(id, window, cx),
            Page::Settings => self.load_settings_fields(window, cx),
        }
    }

    /// Make sure `AppState::anime` knows these anime: ids neither on the list nor cached yet
    /// are read off the UI thread, then the page draws again. Safe to call while rendering
    /// (#125: no store reads in render paths).
    pub(crate) fn want_anime(
        &mut self,
        ids: impl IntoIterator<Item = AnimeId>,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        let loading = &mut self.pages.anime_loading;
        let mut missing = state.unknown_anime(ids);
        missing.retain(|&id| loading.insert(id));
        if missing.is_empty() {
            return;
        }
        let store = state.services.store.clone();
        let read = cx.background_spawn(async move {
            // A failed read caches nothing, so the next render asks again.
            let found = store
                .get_animes(&missing)
                .inspect_err(|e| tracing::warn!("could not read the anime: {e}"))
                .ok();
            (missing, found)
        });
        cx.spawn(async move |this, cx| {
            let (ids, found) = read.await;
            let _ = this.update(cx, |this, cx| {
                for id in &ids {
                    this.pages.anime_loading.remove(id);
                }
                let Some(found) = found else { return };
                this.state.update(cx, |s, cx| {
                    for id in ids {
                        s.off_list.insert(id, None);
                    }
                    for a in found {
                        s.off_list.insert(a.id, Some(a));
                    }
                    s.titles_version += 1;
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// Enter in the global search box: on the Search page run the query (an empty box browses
    /// the filters), elsewhere switch to Search with it (NAV-05). `local` is Ctrl+Enter's
    /// local-only search (SRCH-05).
    pub(crate) fn on_search_enter(&mut self, local: bool, cx: &mut Context<Self>) {
        let text = self.search.read(cx).value().trim().to_string();
        let on_search = matches!(self.state.read(cx).page(), Page::Search);
        if text.is_empty() && !on_search {
            return;
        }
        if !on_search {
            // The Search page's remembered text becomes this query (NAV-05).
            self.page_texts.set(Page::Search, text.clone());
            self.state.update(cx, |s, cx| s.navigate(Page::Search, cx));
        }
        if local {
            self.run_local_search(text, cx);
        } else {
            self.run_search(text, cx);
        }
    }

    /// F5 (NAV-07): refresh what the page shows.
    pub(crate) fn refresh_page(&mut self, cx: &mut Context<Self>) {
        match self.state.read(cx).page() {
            Page::Schedule => {
                self.schedule.update(cx, |p, cx| {
                    p.refresh(true, cx);
                    // All airing reloads the shown week as well, also after it failed (#250).
                    p.reload_all_airing();
                    cx.notify();
                });
            }
            Page::Search => self.search_filters_changed(cx),
            Page::Seasons => self.load_season(true, cx),
            Page::Statistics => self.statistics.update(cx, |p, cx| p.measure(cx)),
            // NAV-07: F5 on the list and the library scans for episodes (LIBR-05).
            Page::AnimeList(_) | Page::Library => {
                self.state
                    .update(cx, |s, cx| s.scan_library(false, true, cx));
            }
            // TOR-06: F5 checks the feed.
            Page::Torrents => self.state.read(cx).services.torrents.check_now(),
            Page::Anime(id) => self.refresh_anime(id, cx),
            Page::Home | Page::History | Page::Settings | Page::NowPlaying => {
                self.state.read(cx).services.sync.synchronize();
            }
        }
        cx.notify();
    }

    /// The selected anime while the page shown has it (#98): what keyboard actions act on.
    /// `selected` itself survives page changes, so the list keeps its highlight on return.
    pub(crate) fn page_selected(&self, cx: &Context<Self>) -> Option<AnimeId> {
        let page = self.state.read(cx).page();
        let collections = self.collections.read(cx);
        let selected = match self.shown_collection(cx) {
            Some(_) => collections.selected,
            None => self.selected,
        };
        selection::page_selection(page, selected, |id| collections.lists(page, id))
    }

    /// Ctrl+= / Ctrl+- on the selected entry (LIST-06).
    pub(crate) fn step_selected(&mut self, delta: i32, cx: &mut Context<Self>) {
        if let Some(id) = self.page_selected(cx) {
            self.state.update(cx, |s, cx| s.increment(id, delta, cx));
        }
    }

    /// Ctrl+0..9 sets the selected entry's score in tens (LIST-07).
    pub(crate) fn score_selected(&mut self, digit: u8, cx: &mut Context<Self>) {
        let Some(id) = self.page_selected(cx) else {
            return;
        };
        self.state.update(cx, |s, cx| {
            if s.row(id).is_some()
                && let Some(v) = s.score_format().score_from_digit(digit)
            {
                s.set_score(id, v, cx);
            }
        });
    }

    /// Open the Find torrents drawer over the current page (anime page, menus). The drawer
    /// belongs to the Torrents page (#126).
    pub(crate) fn open_find_torrents(
        &mut self,
        id: AnimeId,
        episode: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.torrents.update(cx, |t, cx| {
            t.open_find_torrents(id, episode, window, cx);
            cx.notify();
        });
        cx.notify();
    }

    /// Open an anime's Torrent preferences over the current page (anime page). The dialog
    /// belongs to the Torrents page, like the Find drawer.
    pub(crate) fn open_torrent_prefs(
        &mut self,
        id: AnimeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.torrents.update(cx, |t, cx| {
            t.open_torrent_prefs(id, None, window, cx);
        });
        cx.notify();
    }

    /// Esc closes the topmost menu or dialog that `ClearSearch` does not close itself
    /// (#14): page popovers first, then dialogs. True when something closed. The batch
    /// Notes editor keeps its text on Esc (Cancel closes it), like the other editors.
    pub(crate) fn close_overlay_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let pages = &mut self.pages;
        self.collections.update(cx, |p, cx| p.close_on_escape(cx))
            || pages.browser.menu.take().is_some()
            || pages.browser.matching.take().is_some()
            || self.close_settings_fonts(cx)
            || self.torrents.update(cx, |t, cx| t.close_on_escape(cx))
            || self
                .pages
                .list
                .batch
                .take_if(|(kind, _)| *kind != list_actions::BatchInput::Notes)
                .is_some()
            || self.confirm.take().is_some()
    }

    /// Select an anime row and remember it for keyboard actions.
    pub(crate) fn select(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        if self.selected != Some(id) {
            self.selected = Some(id);
            cx.notify();
        }
    }

    pub(crate) fn open_menu(&mut self, menu: ContextMenu, cx: &mut Context<Self>) {
        self.selected = Some(menu.anime);
        self.menu = Some(menu);
        self.pages.list.menu_sub = None;
        cx.notify();
    }

    /// The anime context menu (MEDIA-01/02/03).
    pub(crate) fn render_menu(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (shown, moving) = self.menu_fx.sync(self.menu.as_ref(), cx.reduce_motion());
        if moving {
            window.request_animation_frame();
        }
        let (menu, phase) = shown?;
        if let Some(el) = self.list_menu_override(&menu, cx) {
            return (!phase.is_closing()).then_some(el);
        }
        let theme = Theme::of(cx).clone();
        let id = menu.anime;
        let anime = self.shell_anime(id, cx);
        let state = self.state.read(cx);
        let row = state.row(id).cloned();
        let in_list = row.is_some();
        let unrecognized = state.now.unrecognized.is_some();
        let available = state.available_episodes(id);
        // #303: only the items that apply in this state.
        let shows = menu_items::AnimeMenuFacts {
            in_list,
            progress: row.as_ref().map_or(0, |r| r.entry.progress),
            total: anime.as_ref().and_then(|a| a.total_episodes()),
            status: anime.as_ref().and_then(|a| a.status),
            available: &available,
            has_folder: state.has_anime_folder(id),
            on_anime_page: matches!(state.page(), Page::Anime(p) if p == id),
        }
        .items();

        let item = |key: &'static str, glyph: Option<Icon>, label: SharedString| {
            menu_row(&theme, false)
                .id(ElementId::from(SharedString::from(format!("menu-{key}"))))
                .child(match glyph {
                    Some(g) => icon(g)
                        .size(px(14.0))
                        .text_color(theme.text_muted)
                        .into_any_element(),
                    None => div().w(px(14.0)).into_any_element(),
                })
                .child(label)
        };

        // Primary (N7): open, play, mark the next episode. MEDIA-01 / LIBR-04.
        let mut primary: Vec<AnyElement> = Vec::new();
        if shows.details {
            primary.push(
                item("details", Some(Icon::Info), "Details".into())
                    .on_click(cx.listener(move |this, _, _, cx| this.open_details(id, cx)))
                    .into_any_element(),
            );
        }
        if let Some(n) = shows.play {
            primary.push(
                item("play", Some(Icon::Play), format!("Play episode {n}").into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.state.update(cx, |s, cx| s.play_episode(id, n, cx));
                    }))
                    .into_any_element(),
            );
        }
        if shows.watched_next {
            primary.push(
                item("inc", Some(Icon::Plus), "+1 episode".into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.state.update(cx, |s, cx| s.increment(id, 1, cx));
                    }))
                    .into_any_element(),
            );
        }
        if shows.undo_last {
            primary.push(
                item("dec", Some(Icon::Minus), "-1 episode".into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.state.update(cx, |s, cx| s.increment(id, -1, cx));
                    }))
                    .into_any_element(),
            );
        }

        let mut groups_section: Vec<AnyElement> = vec![
            menu_heading(&theme, if in_list { "Move to" } else { "Add to list" })
                .into_any_element(),
        ];
        let current = row.as_ref().map(|r| r.entry.status.group());
        // Adding offers only the common two; the status can be changed right after.
        let groups: &[ListGroup] = if in_list {
            &ListGroup::ALL
        } else {
            &[ListGroup::Watching, ListGroup::Planning]
        };
        for &group in groups {
            let anime = anime.clone();
            // The current status carries a check, not a hover-like wash (N7).
            let is_current = current == Some(group);
            groups_section.push(
                menu_row(&theme, false)
                    .id(ElementId::from(SharedString::from(format!(
                        "menu-group-{}",
                        group.name()
                    ))))
                    .child(if is_current {
                        icon(Icon::Check)
                            .size(px(14.0))
                            .text_color(theme.accent)
                            .into_any_element()
                    } else {
                        div().w(px(14.0)).flex_none().into_any_element()
                    })
                    .child(group.name())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        let status = group.status();
                        this.state
                            .update(cx, |s, cx| match (&anime, s.row(id).is_some()) {
                                (_, true) => s.set_status(id, status, cx),
                                (Some(a), false) => s.add_to_list(a, status, cx),
                                (None, false) => {}
                            });
                    }))
                    .into_any_element(),
            );
        }

        // LIBR-04 / MEDIA-04: files and playback, then torrents.
        let mut files: Vec<AnyElement> = Vec::new();
        if shows.open_folder {
            files.push(
                item("open-folder", Some(Icon::Folder), "Open folder".into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.state.update(cx, |s, cx| s.open_folder(id, cx));
                    }))
                    .into_any_element(),
            );
        }
        if let Some(url) = anime.as_ref().and_then(|a| a.trailer_url()) {
            files.push(
                item("trailer", Some(Icon::Play), "Watch trailer".into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        cx.open_url(&url);
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        if unrecognized {
            files.push(
                item(
                    "now-playing",
                    Some(Icon::Check),
                    "This is what's playing".into(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    this.state.update(cx, |s, cx| s.set_now_playing(id, cx));
                }))
                .into_any_element(),
            );
        }
        // TOR 9.7: per-anime "Find torrents" drawer.
        if shows.find_torrents {
            files.push(
                item(
                    "find-torrents",
                    Some(Icon::Magnet),
                    "Find torrents\u{2026}".into(),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.menu = None;
                    this.open_find_torrents(id, None, window, cx);
                }))
                .into_any_element(),
            );
        }

        let links = self.menu_extra_rows(&theme, id, anime.is_some(), cx);
        let mut remove: Vec<AnyElement> = Vec::new();
        if in_list {
            remove.push(
                item("remove", Some(Icon::Trash), "Remove from list".into())
                    .text_color(theme.danger)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.state.update(cx, |s, cx| s.remove(id, cx));
                    }))
                    .into_any_element(),
            );
        }
        let card = popover_card(&theme)
            .w(px(220.0))
            .children(menu_items::join_sections(
                vec![primary, groups_section, files, links, remove],
                || menu_separator().into_any_element(),
            ));
        Some(
            deferred(
                anchored()
                    .position(menu.position)
                    .snap_to_window_with_margin(px(8.0))
                    .child(
                        div()
                            .id("anime-menu")
                            .occlude()
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.menu = None;
                                cx.notify();
                            }))
                            .child(seiton_ui::motion::overlay(
                                "anime-menu-in",
                                div().child(frosted(layout::CARD_RADIUS, card)),
                                phase,
                            )),
                    ),
            )
            .priority(1)
            .into_any_element(),
        )
    }

    /// Confirmation dialogs and the details dialog, above everything.
    pub(crate) fn render_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if let Some(el) = self.render_batch_dialog(window, cx) {
            return Some(el);
        }
        if let Some(el) = self.render_match_dialog(window, cx) {
            return Some(el);
        }
        let (shown, moving) = self
            .confirm_fx
            .sync(self.confirm.as_ref(), cx.reduce_motion());
        if moving {
            window.request_animation_frame();
        }
        let (confirm, phase) = shown?;
        let theme = Theme::of(cx).clone();
        let (title, body, action): (SharedString, SharedString, SharedString) = match &confirm {
            Confirm::Remove { ids } => {
                // MEDIA-03: name what goes, the first few titles and how many more.
                let (titles, signed_in): (Vec<String>, bool) = {
                    let s = self.state.read(cx);
                    (
                        ids.iter()
                            .filter_map(|id| s.row(*id).map(|r| r.title.to_string()))
                            .collect(),
                        matches!(s.auth, seiton_sync::AuthState::LoggedIn),
                    )
                };
                let summary = seiton_core::selection::title_list(&titles, REMOVE_TITLES_SHOWN);
                (
                    format!("Remove {} anime from your list?", ids.len()).into(),
                    if signed_in {
                        format!("{summary}. Also removed from AniList. Undo brings them back.")
                    } else {
                        format!("{summary}. Undo brings them back.")
                    }
                    .into(),
                    "Remove".into(),
                )
            }
            Confirm::ClearQueue => (
                "Clear update queue?".into(),
                "Unsent changes will be lost. Use Keep locally to apply them offline only.".into(),
                "Clear queue".into(),
            ),
            Confirm::MergeQueue => (
                "Keep changes locally?".into(),
                "Changes stay local and will not sync to AniList; the next sync overwrites them."
                    .into(),
                "Keep locally".into(),
            ),
            Confirm::ClearHistory => (
                "Clear activity history?".into(),
                "Deletes the local log without affecting your list or pending syncs.".into(),
                "Clear history".into(),
            ),
            Confirm::SwitchAccount {
                previous,
                next,
                queued,
            } => (
                format!("Log in as {next}?").into(),
                format!(
                    "{queued} unsent {} for {previous} will be discarded. Log in as {previous} \
                     and sync first to keep {}.",
                    if *queued == 1 { "change" } else { "changes" },
                    if *queued == 1 { "it" } else { "them" },
                )
                .into(),
                "Discard and log in".into(),
            ),
            Confirm::ResetSettings { page, tab } => (
                format!("Reset {} to defaults?", settings::reset_title(*page, *tab)).into(),
                match (page, tab) {
                    (settings::SettingsPage::Library, _) => {
                        "Restores default settings for this page. Library folders and matching \
                         rules are kept."
                    }
                    (settings::SettingsPage::Account, _) => {
                        "Restores default settings for this page. Your AniList login is kept."
                    }
                    (settings::SettingsPage::Network, _) => {
                        "Restores default settings for this page. Cached data and history are \
                         kept; your proxy password is cleared."
                    }
                    (settings::SettingsPage::Torrents, settings::TorrentTab::Discovery) => {
                        "Restores default settings for this tab. Custom feeds are kept."
                    }
                    (settings::SettingsPage::Torrents, settings::TorrentTab::Clients) => {
                        "Restores default settings for this tab. Saved client passwords are kept."
                    }
                    (settings::SettingsPage::Torrents, _) => {
                        "Restores default settings for this tab. Feeds, filters, and passwords \
                         are kept."
                    }
                    _ => "Restores default settings for this page.",
                }
                .into(),
                "Reset".into(),
            ),
        };
        let is_queue = matches!(confirm, Confirm::ClearQueue);
        let action_button = if matches!(confirm, Confirm::MergeQueue) {
            btn_primary(&theme, action)
        } else {
            btn_danger(&theme, action)
        };
        let card =
            dialog_card(&theme)
                .id("confirm-card")
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.confirm = None;
                    this.forget_switch_token(cx);
                    cx.notify();
                }))
                .child(dialog_title(&theme, title))
                .child(dialog_body(&theme, body))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap(px(8.0))
                        .child(btn_ghost(&theme, "Cancel").id("confirm-cancel").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.confirm = None;
                                this.forget_switch_token(cx);
                                cx.notify();
                            }),
                        ))
                        .when(is_queue, |el| {
                            el.child(
                                btn_ghost(&theme, "Keep locally")
                                    .id("confirm-merge")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm = None;
                                        this.merge_queue(cx);
                                    })),
                            )
                        })
                        .child(action_button.id("confirm-ok").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.confirm = None;
                                this.run_confirm(confirm.clone(), window, cx);
                            },
                        ))),
                );
        Some(seiton_ui::dialog::modal_phase(
            "confirm",
            window.viewport_size(),
            div().child(card),
            phase,
        ))
    }

    fn run_confirm(&mut self, confirm: Confirm, window: &mut Window, cx: &mut Context<Self>) {
        match confirm {
            Confirm::ResetSettings { page, tab } => self.reset_settings_page(page, tab, window, cx),
            Confirm::SwitchAccount { .. } => self.switch_account(cx),
            Confirm::Remove { ids } => {
                self.state.update(cx, |s, cx| s.remove_many(&ids, cx));
            }
            Confirm::ClearQueue => self.state.update(cx, |s, cx| {
                if s.services
                    .store
                    .queue_in_flight()
                    .or_log("the update queue")
                {
                    s.flash("Wait for the current sync to finish", false);
                    cx.notify();
                    return;
                }
                match s.services.store.queue_clear() {
                    Ok(_) => {
                        s.queue_len = 0;
                        s.reload_list();
                    }
                    Err(e) => s.flash(format!("Could not clear the queue: {e}"), true),
                }
                cx.notify();
            }),
            Confirm::MergeQueue => self.merge_queue(cx),
            Confirm::ClearHistory => self.state.update(cx, |s, cx| {
                if let Err(e) = s.services.store.history_clear() {
                    s.flash(format!("Could not clear history: {e}"), true);
                }
                s.refresh_log();
                s.data_version += 1;
                cx.notify();
            }),
        }
        cx.notify();
    }
}
