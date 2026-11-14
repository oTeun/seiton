//! Page bodies, shared page widgets, the anime context menu and confirmation dialogs.

mod anime;
mod anime_episodes;
mod anime_item;
mod cards;
mod collection;
mod history;
mod home;
mod library;
mod library_browser;
mod list;
mod list_actions;
mod list_library;
mod now_playing;
mod play_menu;
mod schedule;
mod search;
mod seasons;
mod selection;
pub(crate) mod settings;
mod statistics;
mod torrent_find;
mod torrent_prefs;
pub(crate) mod torrents;
pub(crate) mod torrents_filters;

pub(crate) use anime_item::{Collection, Step};
pub(crate) use collection::marquee::Marquee;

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
    pub settings: settings::SettingsForm,
    pub search: search::SearchState,
    pub seasons: seasons::SeasonsState,
    pub stats: statistics::StatsState,
    /// Anime whose inline score popover is open (LIST-07).
    pub score_open: Option<AnimeId>,
    /// Position of the column show/hide menu (LIST-02), when open.
    pub column_menu: Option<gpui::Point<gpui::Pixels>>,
    /// Anime List selection, menus and dialogs (LIST-02/15/16, MEDIA-05..07, SET-APP-06).
    pub list: list_actions::ListUi,
    /// Library page file browser (LIBR-08).
    pub browser: library_browser::LibraryBrowser,
    /// Play submenu of the context menu and the now-playing candidate picker (LIBR-06, NP-12).
    pub play: play_menu::PlayMenuState,
    /// Library settings section fields (MATCH-17, SET-LIB-02, SET-REC-04).
    pub library_settings: settings::LibraryForm,
    /// Settings > Appearance font picker (UI-18).
    pub fonts: settings::FontPicker,
    /// Settings > Appearance colour picker (UI-17).
    pub colors: settings::ColorPicker,
    /// Settings > Shortcuts recording state (UI-21).
    pub shortcuts: settings::ShortcutsState,
    /// HIST-02: history row whose inline "Remove?" confirmation is showing.
    pub history_remove: Option<i64>,
    /// Torrents page, filter editor, Torrent preferences and find drawer (TOR-*).
    /// Torrent settings fields (Settings > Torrents).
    pub tor_settings: settings::TorSettingsForm,
    /// The anime page (issue #2).
    pub anime: anime::AnimePage,
    /// Selection, displayed order and keyboard focus of every collection (#104).
    pub items: anime_item::Collections,
    /// Query, view and scroll state of the collection pages (#111).
    pub views: collection::Views,
    /// The Tags filter's field (#111).
    pub tag_input: Entity<InputState>,
    /// Off-list anime being read for `AppState::off_list` (#125).
    pub anime_loading: HashSet<AnimeId>,
    /// Home's Continue watching shelf, for its arrows.
    pub home_shelf: gpui::ScrollHandle,
    /// Ctrl+wheel / pinch travel not yet turned into a card size step (MOTION.md G2).
    pub zoom_travel: f32,
    /// First run: "Continue without" was picked for the AniList step (#155). Not kept, so a
    /// restart before the flow is finished asks again.
    pub onboarding_skipped_account: bool,
}

impl PageState {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        Self {
            settings: settings::SettingsForm::new(window, cx),
            search: search::SearchState::default(),
            seasons: seasons::SeasonsState::default(),
            stats: statistics::StatsState::default(),
            score_open: None,
            column_menu: None,
            list: list_actions::ListUi::new(window, cx),
            browser: Default::default(),
            play: Default::default(),
            library_settings: settings::LibraryForm::new(window, cx),
            fonts: Default::default(),
            colors: Default::default(),
            shortcuts: Default::default(),
            history_remove: None,
            tor_settings: settings::TorSettingsForm::new(window, cx),
            anime: anime::AnimePage::new(window, cx),
            items: Default::default(),
            views: Default::default(),
            tag_input: collection::tag_field(window, cx),
            anime_loading: HashSet::new(),
            home_shelf: gpui::ScrollHandle::new(),
            zoom_travel: 0.0,
            onboarding_skipped_account: false,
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

pub(crate) fn section_title(theme: &Theme, title: &str) -> Div {
    menu_heading(theme, title).px(px(0.0))
}

impl Shell {
    /// Title row plus the body for the current page.
    pub(crate) fn render_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let page = self.state.read(cx).page();
        // The anime page draws its own banner header.
        if let Page::Anime(id) = page {
            return self.anime_page(id, window, cx);
        }
        // Settings draw their own page list and header (#36, redesign).
        if page == Page::Settings {
            return self.settings_body(&theme, window, cx).into_any_element();
        }
        // Home draws its own greeting.
        if page == Page::Home {
            return self.home_page(cx);
        }
        // The collection pages (#111): the Anime List, Search and Seasons draw their own
        // headers above the shared filter bar and items.
        if let Some(c) = anime_item::Collection::of(page)
            && c != anime_item::Collection::Library
        {
            return self.collection_page(c, window, cx);
        }
        // The schedule's title is the week it shows (AIR-01).
        if page == Page::Schedule {
            return self.schedule_page(&theme, window, cx);
        }
        // Now Playing draws its own hero with the cover, playback and list update.
        if let Page::NowPlaying = page {
            return self.now_playing_page(cx);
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
        let (subtitle, body, scrolls): (SharedString, AnyElement, bool) = match page {
            Page::Statistics => (
                "".into(),
                self.statistics_body(&theme, cx).into_any_element(),
                true,
            ),
            Page::History => (
                "".into(),
                self.history_body(&theme, cx).into_any_element(),
                true,
            ),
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
        };
        let body = if scrolls {
            seiton_ui::scroll::scroll_column(
                "page-scroll",
                &self.scroll,
                div().px(px(layout::PAGE_GUTTER)).pb(px(24.0)).child(body),
            )
            .into_any_element()
        } else {
            div()
                .size_full()
                .px(px(layout::PAGE_GUTTER))
                .pb(px(8.0))
                .child(body)
                .into_any_element()
        };
        page_frame(&theme, page.title(), subtitle, body).into_any_element()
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
        self.pages.score_open = None;
        self.pages.column_menu = None;
        self.pages.browser.menu = None;
        self.close_settings_overlays(cx);
        self.pages.list.batch = None;
        self.torrents.update(cx, |t, cx| {
            t.ui.close_overlays();
            cx.notify();
        });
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
        self.state.update(cx, |s, _| s.cancel_episode_images());
        match page {
            // Posters load lazily as cards are drawn; retry the ones that failed before.
            Page::AnimeList(_) => self.state.update(cx, |s, _| s.posters.forget_missing()),
            Page::Home => self.load_home(cx),
            Page::Schedule => self.load_schedule(cx),
            Page::Seasons => self.load_season(false, cx),
            Page::Statistics => self.load_stats(cx),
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
        let missing: Vec<AnimeId> = ids
            .into_iter()
            .filter(|&id| {
                state.row(id).is_none() && !state.off_list.contains_key(&id) && loading.insert(id)
            })
            .collect();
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
                self.refresh_schedule(true, cx);
                // All airing reloads the shown week as well, also after it failed (#250).
                self.reload_all_airing();
                cx.notify();
            }
            Page::Search => self.search_filters_changed(cx),
            Page::Seasons => self.load_season(true, cx),
            Page::Statistics => self.load_stats(cx),
            // NAV-07: F5 on the list and the library scans for episodes (LIBR-05).
            Page::AnimeList(_) | Page::Library => {
                self.state.update(cx, |s, cx| s.scan_library(false, cx));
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
        selection::page_selection(page, self.selected, |id| match page {
            Page::AnimeList(_) => self.pages.items.order(Collection::List).contains(&id),
            Page::Search => self.pages.search.shows(id),
            Page::Seasons => self.pages.seasons.anime(id).is_some(),
            _ => false,
        })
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
        pages.score_open.take().is_some()
            || pages.column_menu.take().is_some()
            || pages.browser.menu.take().is_some()
            || std::mem::take(&mut pages.fonts.open)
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
        self.pages.score_open = None;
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
        let state = self.state.read(cx);
        let row = state.row(menu.anime).cloned();
        let anime = self.find_anime(menu.anime, cx);
        let in_list = row.is_some();
        let id = menu.anime;
        let unrecognized = state.now.unrecognized.is_some();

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

        let mut card = popover_card(&theme)
            .w(px(220.0))
            .child(
                item("details", Some(Icon::Info), "Details".into())
                    .on_click(cx.listener(move |this, _, _, cx| this.open_details(id, cx))),
            )
            // MEDIA-01: search AniList for the title; refetch the anime from AniList.
            .child(
                item("search", Some(Icon::Search), "Search".into()).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.menu = None;
                        let title = this.state.read(cx).display_title(id);
                        this.search_for(title, false, window, cx);
                    },
                )),
            )
            .child(
                item("refresh", Some(Icon::Sync), "Refresh".into()).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.menu = None;
                        this.refresh_anime(id, cx);
                        cx.notify();
                    },
                )),
            );
        // Primary (N7): open, play, mark the next episode.
        if in_list {
            // LIBR-04/06: Play next plus the Play submenu (play_menu.rs).
            card = self.play_menu_items(&theme, card, id, cx);
            card = card
                .child(
                    item("inc", Some(Icon::Plus), "Watched next episode".into()).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.menu = None;
                            this.state.update(cx, |s, cx| s.increment(id, 1, cx));
                        }),
                    ),
                )
                .child(
                    item("dec", Some(Icon::Minus), "Undo last episode".into()).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.menu = None;
                            this.state.update(cx, |s, cx| s.increment(id, -1, cx));
                        }),
                    ),
                );
        }
        card = card.child(menu_separator()).child(menu_heading(
            &theme,
            if in_list { "Move to" } else { "Add to list" },
        ));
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
            card = card.child(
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
                    })),
            );
        }
        // LIBR-04 / MEDIA-01 / MEDIA-04: playback entries.
        // Files and playback, then torrents.
        card = card.child(menu_separator());
        card = card.child(
            item("open-folder", Some(Icon::Folder), "Open folder".into()).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.menu = None;
                    this.state.update(cx, |s, cx| s.open_folder(id, cx));
                },
            )),
        );
        if let Some(url) = anime.as_ref().and_then(|a| a.trailer_url()) {
            card = card.child(
                item("trailer", Some(Icon::Play), "Watch trailer".into()).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.menu = None;
                        cx.open_url(&url);
                        cx.notify();
                    },
                )),
            );
        }
        if unrecognized {
            card = card.child(
                item(
                    "now-playing",
                    Some(Icon::Check),
                    "This is what's playing".into(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    this.state.update(cx, |s, cx| s.set_now_playing(id, cx));
                })),
            );
        }
        // TOR 9.7: per-anime "Find torrents" drawer.
        card = card.child(
            item(
                "find-torrents",
                Some(Icon::Magnet),
                "Find torrents...".into(),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.menu = None;
                this.open_find_torrents(id, None, window, cx);
            })),
        );
        card = self.menu_extra_rows(card, &theme, id, cx);
        if row.is_some() {
            card = card.child(menu_separator()).child(
                item("remove", Some(Icon::Trash), "Remove from list".into())
                    .text_color(theme.danger)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.state.update(cx, |s, cx| s.remove(id, cx));
                    })),
            );
        }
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
                let titles: Vec<String> = {
                    let s = self.state.read(cx);
                    ids.iter()
                        .filter_map(|id| s.row(*id).map(|r| r.title.to_string()))
                        .collect()
                };
                (
                    format!("Remove {} anime from your list?", ids.len()).into(),
                    format!(
                        "{}. They are removed from your AniList list too. Undo brings them back.",
                        seiton_core::selection::title_list(&titles, REMOVE_TITLES_SHOWN)
                    )
                    .into(),
                    "Remove".into(),
                )
            }
            Confirm::ClearQueue => (
                "Clear the update queue?".into(),
                "Changes that have not been sent to AniList will be lost. Keep locally applies \
                 them to your list here without sending them."
                    .into(),
                "Clear queue".into(),
            ),
            Confirm::MergeQueue => (
                "Keep changes locally?".into(),
                "They stay in your list on this computer but are not sent to AniList. The next \
                 sync from AniList brings back AniList's values."
                    .into(),
                "Keep locally".into(),
            ),
            Confirm::ClearHistory => (
                "Clear history?".into(),
                "The local history log is deleted. Your list and anything waiting to sync are \
                 not affected."
                    .into(),
                "Clear history".into(),
            ),
            Confirm::SwitchAccount {
                previous,
                next,
                queued,
            } => (
                format!("Log in as {next}?").into(),
                format!(
                    "{queued} {} made as {previous} {} not synced yet. Logging in as {next} \
                     discards {} and loads {next}'s list. To keep {}, cancel, log in as \
                     {previous} and sync first.",
                    if *queued == 1 { "change" } else { "changes" },
                    if *queued == 1 { "is" } else { "are" },
                    if *queued == 1 { "it" } else { "them" },
                    if *queued == 1 { "it" } else { "them" },
                )
                .into(),
                "Discard and log in".into(),
            ),
            Confirm::ResetSettings { page, tab } => (
                format!("Reset {} to defaults?", settings::reset_title(*page, *tab)).into(),
                "The settings on this page go back to their defaults. Library folders, rules, \
                 feeds, filters and passwords are kept."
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
                    this.pages.settings.switch_token = None;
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
                                this.pages.settings.switch_token = None;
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
            Confirm::SwitchAccount { .. } => {
                if let Some(token) = self.pages.settings.switch_token.take() {
                    self.save_token_and_login(token, seiton_sync::QueuedEdits::Discard, cx);
                }
            }
            Confirm::Remove { ids } => {
                self.state.update(cx, |s, cx| s.remove_many(&ids, cx));
            }
            Confirm::ClearQueue => self.state.update(cx, |s, cx| {
                if s.services
                    .store
                    .queue_in_flight()
                    .or_log("the update queue")
                {
                    s.flash("Please wait until the current update is sent.", false);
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
