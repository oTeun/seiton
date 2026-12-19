//! Settings (SET-*), split into pages with a sidebar (#36). Each page module returns its
//! [`Section`]s; this module draws the sidebar and the selected page. Shared rows, cards and
//! controls live in [`kit`].

mod about;
mod account;
mod appearance;
mod backdrop;
mod color_picker;
mod fields;
mod general;
mod kit;
mod library;
mod list;
mod network;
mod playback;
mod reset;
mod shortcuts;
mod slider;
mod torrents;
mod validate;

pub(crate) use library::pick_library_folders;

use std::collections::HashSet;

use gpui::{
    AppContext as _, Context, Div, ElementId, Entity, InteractiveElement as _, ParentElement as _,
    Render, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, point, prelude::FluentBuilder as _, px,
};
use gpui_base::input::{InputEvent, InputState, TextareaState};
use seiton_core::AnimeId;
use seiton_core::links::{ExternalLink, parse_external_links};
use seiton_ui::button::icon_button;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::search_field;
use seiton_ui::menu::{float, menu_heading, menu_row, popover_card};
use seiton_ui::tabs::{underline_bar, underline_tab};
use seiton_ui::theme::{Theme, ink, layout, wash};
use seiton_ui::typography::ui_size;

use appearance::FontPicker;
use color_picker::ColorPicker;
use fields::{bind, bind_text_area};
use kit::{Section, matches, search_words};
pub(crate) use kit::{segmented, setting_row, settings_card};
use library::LibraryForm;
use shortcuts::ShortcutsState;
use torrents::TorSettingsForm;

use crate::pages::section_title;
use crate::pages::torrents::TorrentsPage;
use crate::shell::{Confirm, Shell};
use crate::state::AppState;

/// Width of the settings page list.
const NAV_WIDTH: f32 = 232.0;
/// `select_open` key of the page's ⋯ menu.
const PAGE_MENU: &str = "settings-page-menu";
/// The groups of the page list, in order.
const GROUPS: [&str; 4] = ["App", "Your list", "Watching", "System"];

/// A page of the settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsPage {
    #[default]
    General,
    Account,
    Appearance,
    List,
    Library,
    Playback,
    Torrents,
    Network,
    Shortcuts,
    About,
}

impl SettingsPage {
    /// In the order of the page list (and of search results).
    pub const ALL: [SettingsPage; 10] = [
        SettingsPage::General,
        SettingsPage::Appearance,
        SettingsPage::Shortcuts,
        SettingsPage::Account,
        SettingsPage::List,
        SettingsPage::Library,
        SettingsPage::Playback,
        SettingsPage::Torrents,
        SettingsPage::Network,
        SettingsPage::About,
    ];

    /// The page list group (one of [`GROUPS`]).
    fn group(self) -> &'static str {
        match self {
            SettingsPage::General | SettingsPage::Appearance | SettingsPage::Shortcuts => "App",
            SettingsPage::Account | SettingsPage::List => "Your list",
            SettingsPage::Library | SettingsPage::Playback | SettingsPage::Torrents => "Watching",
            SettingsPage::Network | SettingsPage::About => "System",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SettingsPage::General => "General",
            SettingsPage::Account => "Account & Sync",
            SettingsPage::Appearance => "Appearance",
            SettingsPage::List => "Anime List",
            SettingsPage::Library => "Library",
            SettingsPage::Playback => "Playback",
            SettingsPage::Torrents => "Torrents",
            SettingsPage::Network => "Network & Storage",
            SettingsPage::Shortcuts => "Shortcuts",
            SettingsPage::About => "About",
        }
    }

    fn glyph(self) -> Icon {
        match self {
            SettingsPage::General => Icon::Settings,
            SettingsPage::Account => Icon::User,
            SettingsPage::Appearance => Icon::Filter,
            SettingsPage::List => Icon::List,
            SettingsPage::Library => Icon::Folder,
            SettingsPage::Playback => Icon::Play,
            SettingsPage::Torrents => Icon::Magnet,
            SettingsPage::Network => Icon::Sync,
            SettingsPage::Shortcuts => Icon::Grid,
            SettingsPage::About => Icon::Info,
        }
    }
}

/// "General", or "Torrents > Clients" for a torrent tab (the reset dialog).
pub(crate) fn reset_title(page: SettingsPage, tab: TorrentTab) -> String {
    if page == SettingsPage::Torrents {
        format!("{} \u{203a} {}", page.label(), tab.label())
    } else {
        page.label().to_string()
    }
}

/// The tabs of Settings > Torrents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TorrentTab {
    /// Automatic downloads first (#165): the switch most people look for.
    #[default]
    Automatic,
    Discovery,
    Downloads,
    Clients,
    Filters,
}

impl TorrentTab {
    pub const ALL: [TorrentTab; 5] = [
        TorrentTab::Automatic,
        TorrentTab::Discovery,
        TorrentTab::Downloads,
        TorrentTab::Clients,
        TorrentTab::Filters,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TorrentTab::Automatic => "Automatic downloads",
            TorrentTab::Discovery => "Feeds",
            TorrentTab::Downloads => "Downloads",
            TorrentTab::Clients => "Clients",
            TorrentTab::Filters => "Filters",
        }
    }
}

/// The settings page's own state: which page is open, account fields and login progress.
pub struct SettingsForm {
    pub page: SettingsPage,
    pub torrent_tab: TorrentTab,
    /// Filters rows across every page while not empty.
    pub search: Entity<InputState>,
    pub username: Entity<InputState>,
    pub token: Entity<InputState>,
    pub login_busy: bool,
    pub login_error: Option<String>,
    /// #243: a verified token for another account, held while the user decides what happens
    /// to the edits queued for the previous one (`Confirm::SwitchAccount`). Memory only.
    pub switch_token: Option<seiton_anilist::AccessToken>,
    pub more: network::MoreForm,
    /// Inline messages and saved texts of the auto-saving fields.
    pub fields: fields::FieldState,
    /// Open Advanced folds, by key (see `SettingsView::fold_trigger`).
    pub folds: HashSet<&'static str>,
    /// Settings > Anime List: the external links editor (SET-APP-06).
    pub links: Entity<TextareaState>,
}

impl SettingsForm {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let username = super::text_field(window, cx, "AniList username");
        bind(
            window,
            cx,
            "Public list",
            &username,
            validate::trimmed,
            |this, v, _, cx| {
                if this.state.read(cx).settings.account.username != v {
                    this.update_settings(cx, |s| s.account.username = v);
                    this.state.read(cx).services.sync.synchronize();
                }
            },
        );
        let search = super::text_field(window, cx, "Search settings");
        cx.subscribe_in(&search, window, |_, _, ev: &InputEvent, _, cx| {
            if let InputEvent::Change = ev {
                cx.notify();
            }
        })
        .detach();
        // `rows(n)` alone only sets a one-line minimum height; auto-grow reserves the rows and
        // grows with the text up to the cap, then scrolls (#36).
        let links = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(8, 24)
                .placeholder("Name|https://example.com")
        });
        // Settings > Anime List: saved when the editor loses focus (#36).
        bind_text_area(window, cx, &links, |this, text, _, cx| {
            if this.state.read(cx).settings.list.external_links == text {
                return;
            }
            let n = parse_external_links(&text)
                .iter()
                .filter(|l| matches!(l, ExternalLink::Link { .. }))
                .count();
            this.update_settings(cx, |s| s.list.external_links = text);
            this.state.update(cx, |s, cx| {
                s.flash(format!("External links saved ({n})."), false);
                cx.notify();
            });
        });
        Self {
            page: SettingsPage::default(),
            torrent_tab: TorrentTab::default(),
            search,
            username,
            token: super::text_field(window, cx, "Paste an access token"),
            login_busy: false,
            login_error: None,
            switch_token: None,
            more: network::MoreForm::new(window, cx),
            fields: Default::default(),
            folds: HashSet::new(),
            links,
        }
    }
}

fn nav_row(theme: &Theme, page: SettingsPage, active: bool) -> Stateful<Div> {
    let text = theme.text;
    div()
        .id(ElementId::from(SharedString::from(format!(
            "settings-nav-{page:?}"
        ))))
        .h(px(32.0))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .px(px(10.0))
        .rounded(px(layout::CONTROL_RADIUS))
        .text_size(ui_size(layout::TEXT_BODY))
        .cursor_pointer()
        .text_color(if active { text } else { theme.text_muted })
        .when(active, |el| {
            el.relative()
                .bg(theme.selected_bg())
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(crate::sidebar::sel_tick(theme, 32.0))
        })
        .when(!active, |el| {
            el.hover(move |s| s.bg(wash(0.06)).text_color(text))
        })
        .child(icon(page.glyph()).size(px(14.0)))
        .child(div().flex_1().min_w_0().truncate().child(page.label()))
}

/// What the Settings page asks of the [`Shell`] (#300), like the Torrents page's
/// `PageEvent`: emitted rather than called, so the page never updates the Shell while the
/// Shell is updating it.
#[derive(Clone, Debug)]
pub enum SettingsEvent {
    /// Ask before acting: reset a page (#36) or switch accounts (#243). The dialog is the
    /// Shell's.
    Confirm(Confirm),
    /// Read these off-list anime into `AppState` (#125), for the queued changes on
    /// Account & Sync.
    WantAnime(Vec<AnimeId>),
    /// Login started, finished or failed: Home's first-run steps show it too (#155).
    LoginChanged,
    /// Open the mpv / qBittorrent setup helper dialog.
    OpenSetupHelper(crate::setup_helper::Tool),
}

/// The Settings page as its own view (#300, like Torrents in #126). Its form state lives
/// here, so typing in a field, a picker's hover or a recording notify this entity, not the
/// [`Shell`]. The Shell draws it as a cached view and keeps the app-wide parts: navigation,
/// the confirmation dialog and the keystroke interceptor, which hands keys to
/// [`SettingsView::record_shortcut_key`].
pub struct SettingsView {
    pub(crate) state: Entity<AppState>,
    pub(crate) form: SettingsForm,
    /// Library settings section fields (MATCH-17, SET-LIB-02, SET-REC-04).
    library: LibraryForm,
    /// Settings > Appearance font picker (UI-18).
    fonts: FontPicker,
    /// Settings > Appearance colour picker (UI-17).
    colors: ColorPicker,
    backdrop: backdrop::BackdropPicker,
    /// Settings > Shortcuts recording state (UI-21).
    shortcuts: ShortcutsState,
    /// Torrent settings fields (Settings > Torrents).
    tor: TorSettingsForm,
    /// Which select popover is open (by id), if any.
    select_open: Option<&'static str>,
    /// The Shell's page scroll, so Back and Forward put Settings back where it was (UX.md N3).
    scroll: ScrollHandle,
    /// Settings > Torrents > Filters draws the Torrents page's filter editor.
    torrents: Entity<TorrentsPage>,
}

impl gpui::EventEmitter<SettingsEvent> for SettingsView {}

impl SettingsView {
    pub fn new(
        state: Entity<AppState>,
        torrents: Entity<TorrentsPage>,
        scroll: ScrollHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Settings, the account, the queue and the caches live in `AppState`.
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        // The filter editor is the Torrents page's: draw again when it changes, while shown.
        cx.observe(&torrents, |this, _, cx| {
            let shown = this.form.page == SettingsPage::Torrents
                && this.form.torrent_tab == TorrentTab::Filters;
            if shown || !this.form.search.read(cx).value().is_empty() {
                cx.notify();
            }
        })
        .detach();
        Self {
            state,
            form: SettingsForm::new(window, cx),
            library: LibraryForm::new(window, cx),
            fonts: Default::default(),
            colors: Default::default(),
            backdrop: Default::default(),
            shortcuts: Default::default(),
            tor: TorSettingsForm::new(window, cx),
            select_open: None,
            scroll,
            torrents,
        }
    }

    /// Outside-press handler for a floated select: closes whichever is open.
    pub(crate) fn dismiss_select(
        cx: &mut Context<Self>,
    ) -> impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static {
        cx.listener(|this, _, _, cx| {
            this.select_open = None;
            cx.notify();
        })
    }

    /// Esc (#14) on an open select or the font picker: close it. True when one closed.
    fn close_select_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = self.select_open.take().is_some();
        if closed {
            cx.notify();
        }
        closed
    }

    /// Esc on the open font picker: close it. True when it was open.
    fn close_fonts_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = std::mem::take(&mut self.fonts.open);
        if closed {
            cx.notify();
        }
        closed
    }

    /// Ask the Shell to read off-list anime that `AppState` does not know yet (#125).
    fn want_anime(&mut self, ids: Vec<AnimeId>, cx: &mut Context<Self>) {
        let missing = self.state.read(cx).unknown_anime(ids);
        if !missing.is_empty() {
            cx.emit(SettingsEvent::WantAnime(missing));
        }
    }

    /// Draw again, and let Home's first-run steps follow the login (#155).
    fn login_changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(SettingsEvent::LoginChanged);
        cx.notify();
    }

    /// Put the current settings back into the Settings fields after the setup helper changed them.
    pub(crate) fn sync_setup_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.state.read(cx).settings.clone();
        self.form.more.sync_from(&s, window, cx);
        self.sync_torrent_settings(window, cx);
    }

    /// Load the external links text into the editor (Settings opened).
    fn sync_links(&self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.form
            .links
            .update(cx, |i, cx| i.set_value(text, window, cx));
    }

    /// Open `page` (Torrents' Settings button, the first-run "Set up account"); the Shell
    /// navigates (`Shell::open_settings_at`).
    fn open_at(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        // About dialog > More... gets here while already on Settings, where neither the page
        // change nor `show_settings_page` runs: stop a shortcut recording here too (#240).
        self.close_settings_overlays(cx);
        // Not on the settings yet (or about to reload them): no text is pending.
        if self.form.page != page {
            self.form.page = page;
            self.select_open = None;
        }
        cx.notify();
    }

    fn show_settings_page(
        &mut self,
        page: SettingsPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_settings_search(window, cx);
        self.close_settings_overlays(cx);
        if self.form.page != page {
            self.commit_settings_fields(window, cx);
            self.form.page = page;
            self.select_open = None;
            self.scroll.set_offset(point(px(0.0), px(0.0)));
        }
        cx.notify();
    }

    /// Stop shortcut recording (UI-21) and close the colour (UI-17) and font (UI-18) pickers.
    /// They belong to the settings page they opened on: left running, recording would bind
    /// the next key pressed anywhere in the app (#240).
    pub(crate) fn close_settings_overlays(&mut self, cx: &mut Context<Self>) {
        self.shortcuts.stop();
        self.fonts.open = false;
        if self.colors.is_open() {
            self.close_color_picker(cx);
        }
    }

    fn clear_settings_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let search = self.form.search.clone();
        if !search.read(cx).value().is_empty() {
            search.update(cx, |i, cx| i.set_value("", window, cx));
        }
    }

    /// Open a page (and torrent tab) from a search result.
    fn open_search_result(
        &mut self,
        page: SettingsPage,
        tab: Option<TorrentTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = tab
            && self.form.torrent_tab != tab
        {
            self.form.torrent_tab = tab;
            self.tor.clear_transient();
        }
        self.show_settings_page(page, window, cx);
        self.scroll.set_offset(point(px(0.0), px(0.0)));
    }

    /// Search results: the matching rows of every page, under a heading that opens the page.
    fn settings_search_results(
        &mut self,
        words: &[String],
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut groups: Vec<(SettingsPage, Option<TorrentTab>, Vec<Section>)> = Vec::new();
        for page in SettingsPage::ALL {
            if page == SettingsPage::Torrents {
                let mut by_tab: Vec<(TorrentTab, Vec<Section>)> =
                    TorrentTab::ALL.map(|t| (t, Vec::new())).into();
                for (tab, section) in self.settings_torrents(theme, cx) {
                    if let Some((_, list)) = by_tab.iter_mut().find(|(t, _)| *t == tab) {
                        list.push(section);
                    }
                }
                groups.extend(by_tab.into_iter().map(|(t, list)| (page, Some(t), list)));
            } else {
                let sections = self.settings_sections(page, theme, window, cx);
                groups.push((page, None, sections));
            }
        }
        let accent = theme.accent;
        let mut results = div().flex().flex_col().gap(px(20.0));
        let mut found = false;
        for (page, tab, sections) in groups {
            let title = match tab {
                Some(t) => format!("{} \u{203a} {}", page.label(), t.label()),
                None => page.label().to_string(),
            };
            // A matching page name shows the whole page.
            let all: &[String] = if matches(words, &title) { &[] } else { words };
            let shown: Vec<Div> = sections
                .into_iter()
                .filter_map(|s| s.render(theme, all))
                .collect();
            if shown.is_empty() {
                continue;
            }
            found = true;
            let heading = div()
                .id(ElementId::from(SharedString::from(format!(
                    "settings-result-{page:?}-{tab:?}"
                ))))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .text_size(ui_size(layout::TEXT_TITLE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .hover(move |s| s.text_color(accent))
                .child(title)
                .child(icon(Icon::ArrowRight).size(px(14.0)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_search_result(page, tab, window, cx)
                }));
            results = results.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(heading)
                    .children(shown),
            );
        }
        if !found {
            results = results.child(
                div()
                    .py(px(24.0))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child("No settings match your search."),
            );
        }
        results
    }

    /// Put one page (or torrent tab) back to its defaults (after the confirmation).
    pub(crate) fn reset_settings_page(
        &mut self,
        page: SettingsPage,
        tab: TorrentTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Pending text on other pages is saved first; this page's is replaced.
        self.commit_settings_fields(window, cx);
        match page {
            SettingsPage::Appearance => {
                crate::appearance::update(&self.state, cx, |a| *a = Default::default())
            }
            SettingsPage::Torrents => self.state.update(cx, |s, _| {
                s.update_torrent_settings(|t| reset::reset_torrents(tab, t))
            }),
            _ => {
                let before = self.state.read(cx).settings.clone();
                self.update_settings(cx, |s| reset::reset_settings(page, s));
                if page == SettingsPage::Network {
                    // The proxy password is not in the settings: remove it too (#249).
                    if let Err(e) =
                        seiton_platform::secrets::save_secret(crate::services::PROXY_SECRET, "")
                    {
                        tracing::warn!("could not remove the proxy password: {e}");
                    }
                }
                let after = self.state.read(cx).settings.clone();
                self.state.update(cx, |s, cx| {
                    if before.startup.autostart != after.startup.autostart {
                        crate::system::set_autostart(s, after.startup.autostart);
                    }
                    if before.library.watch_folders != after.library.watch_folders {
                        s.restart_watcher(cx);
                    }
                    if before.library.min_file_size_mb != after.library.min_file_size_mb {
                        s.scan_library(false, false, cx);
                    }
                    if before.app.title_language != after.app.title_language {
                        s.reload_list();
                    }
                    s.data_version += 1;
                });
            }
        }
        self.state.update(cx, |s, cx| {
            s.flash(
                format!("{} reset to defaults.", reset_title(page, tab)),
                false,
            );
            cx.notify();
        });
        self.load_settings_fields(window, cx);
    }

    /// Load the stored values into every settings text field (Settings opened).
    pub(crate) fn load_settings_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.state.read(cx).settings.clone();
        let user = s.account.username.clone();
        self.form
            .username
            .update(cx, |i, cx| i.set_value(user, window, cx));
        self.form.more.sync_from(&s, window, cx);
        self.sync_links(&s.list.external_links, window, cx);
        self.library.sync_from(&s, window, cx);
        self.sync_torrent_settings(window, cx);
        self.mark_settings_fields_saved(cx);
        self.load_cache_sizes(cx);
    }

    /// The sections of `page`.
    fn settings_sections(
        &mut self,
        page: SettingsPage,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        match page {
            SettingsPage::General => self.settings_general(theme, cx),
            SettingsPage::Account => self.settings_account(theme, cx),
            SettingsPage::Appearance => self.settings_appearance(theme, window, cx),
            SettingsPage::List => self.settings_list(theme, cx),
            SettingsPage::Library => self.settings_library(theme, cx),
            SettingsPage::Playback => self.settings_playback(theme, cx),
            SettingsPage::Torrents => {
                let tab = self.form.torrent_tab;
                self.settings_torrents(theme, cx)
                    .into_iter()
                    .filter(|(t, _)| *t == tab)
                    .map(|(_, s)| s)
                    .collect()
            }
            SettingsPage::Network => self.settings_network(theme, cx),
            SettingsPage::Shortcuts => self.settings_shortcuts(theme, cx),
            SettingsPage::About => self.settings_about(theme, cx),
        }
    }

    fn torrent_tabs(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let current = self.form.torrent_tab;
        underline_bar(theme, "settings-tor-tabs").children(
            TorrentTab::ALL.into_iter().enumerate().map(|(ix, t)| {
                underline_tab(
                    theme,
                    "settings-tor-tabs",
                    ix,
                    t.label(),
                    None,
                    t == current,
                )
                .id(ElementId::from(SharedString::from(format!(
                    "settings-tor-tab-{t:?}"
                ))))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.commit_settings_fields(window, cx);
                    this.form.torrent_tab = t;
                    this.select_open = None;
                    this.tor.clear_transient();
                    cx.notify();
                }))
            }),
        )
    }

    /// The account at the top of the page list: who is logged in and whether every change
    /// reached AniList. Offline changes are "waiting" in grey; only changes AniList rejected
    /// use the warning colour. Opens Account & Sync.
    fn settings_account_card(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let sum = account::sync_summary(self.state.read(cx));
        let name = sum.name.clone().unwrap_or_else(|| "AniList".to_string());
        let avatar = div()
            .size(px(32.0))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(ui_size(layout::TEXT_BODY))
            .font_weight(gpui::FontWeight::SEMIBOLD);
        let avatar = match sum.name.as_ref().filter(|_| sum.logged_in) {
            Some(n) => avatar
                .bg(theme.accent_strong)
                .text_color(theme.on_accent)
                .child(n.chars().next().unwrap_or('?').to_uppercase().to_string()),
            None => avatar
                .bg(ink(0.10))
                .child(icon(Icon::User).size(px(14.0)).text_color(theme.text_faint)),
        };
        let (glyph, color, status) = sum.status(theme);
        div()
            .id("settings-account-card")
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(layout::PANEL_RADIUS))
            .cursor_pointer()
            .hover(|s| s.bg(wash(0.06)))
            .child(avatar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_size(ui_size(layout::TEXT_BODY))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(color)
                            .when_some(glyph, |el, g| el.child(icon(g).size(px(12.0))))
                            .child(div().truncate().child(status)),
                    ),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.show_settings_page(SettingsPage::Account, window, cx)
            }))
    }

    /// The page list: account, search, then the pages in their groups.
    fn settings_nav(
        &mut self,
        theme: &Theme,
        search: &Entity<InputState>,
        searching: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let current = self.form.page;
        let sum = account::sync_summary(self.state.read(cx));
        // Scrollable nav groups so short windows never clip the bottom sections (#348).
        let mut groups = div()
            .id("settings-nav-groups")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .pb(px(18.0));
        for group in GROUPS {
            let mut list = div()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(section_title(theme, group).px(px(10.0)).pb(px(4.0)));
            for p in SettingsPage::ALL.into_iter().filter(|p| p.group() == group) {
                // The same count badges as the main sidebar's rows.
                let badge = if p != SettingsPage::Account {
                    None
                } else if sum.failed > 0 {
                    Some(
                        seiton_ui::badge::badge(theme, sum.failed.to_string())
                            .text_color(theme.warning),
                    )
                } else if sum.waiting > 0 {
                    Some(seiton_ui::badge::badge_accent(
                        theme,
                        sum.waiting.to_string(),
                    ))
                } else {
                    None
                };
                list = list.child(
                    nav_row(theme, p, !searching && p == current)
                        .children(badge)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show_settings_page(p, window, cx)
                        })),
                );
            }
            groups = groups.child(list);
        }
        div()
            .w(px(NAV_WIDTH))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(18.0))
            .px(px(12.0))
            .pt(px(18.0))
            .border_r_1()
            .border_color(theme.border)
            .child(self.settings_account_card(theme, cx))
            .child(search_field(theme, search).flex_none())
            .child(groups)
    }

    /// Title and the ⋯ menu with "Reset to defaults…" of the open page.
    fn settings_header(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let (page, tab) = (self.form.page, self.form.torrent_tab);
        let open = self.select_open == Some(PAGE_MENU);
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(page.label()),
                    ),
            )
            .when(reset::resettable(page, tab), |el| {
                let menu = popover_card(theme)
                    .w(px(240.0))
                    .child(menu_heading(theme, &reset_title(page, tab)))
                    .child(
                        menu_row(theme, false)
                            .id("settings-reset-page")
                            .child("Reset to defaults…")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_open = None;
                                cx.emit(SettingsEvent::Confirm(Confirm::ResetSettings {
                                    page,
                                    tab,
                                }));
                                cx.notify();
                            })),
                    );
                el.child(
                    div()
                        .relative()
                        .flex_none()
                        .child(
                            icon_button(theme, Icon::More, true)
                                .size(ui_size(layout::CONTROL_H))
                                .id("settings-page-menu-button")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.select_open = if this.select_open == Some(PAGE_MENU) {
                                        None
                                    } else {
                                        Some(PAGE_MENU)
                                    };
                                    cx.notify();
                                })),
                        )
                        .when(open, |el| {
                            // Right-aligned under the button.
                            el.child(div().absolute().top_0().right_0().w(px(240.0)).child(float(
                                PAGE_MENU,
                                menu,
                                layout::CONTROL_H + 4.0,
                                SettingsView::dismiss_select(cx),
                            )))
                        }),
                )
            })
    }

    fn settings_body(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let page = self.form.page;
        let search = self.form.search.clone();
        let words = search_words(&search.read(cx).value());
        let nav = self.settings_nav(theme, &search, !words.is_empty(), cx);

        let content = if words.is_empty() {
            let mut content = div()
                .flex()
                .flex_col()
                .gap(px(40.0))
                .child(self.settings_header(theme, cx));
            if page == SettingsPage::Torrents {
                content = content.child(self.torrent_tabs(theme, cx));
            }
            let sections = self.settings_sections(page, theme, window, cx);
            content.children(sections.into_iter().filter_map(|s| s.render(theme, &[])))
        } else {
            self.settings_search_results(&words, theme, window, cx)
        };

        div().size_full().flex().flex_row().child(nav).child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(seiton_ui::scroll::scroll_column(
                    "settings-scroll",
                    &self.scroll,
                    div()
                        .px(px(48.0))
                        .pt(px(40.0))
                        .pb(px(64.0))
                        // In a row, so the capped width is settled before heights are measured: on the
                        // cards themselves the cap let wrapped rows outgrow their card and clip.
                        .flex()
                        .flex_row()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .max_w(px(layout::CONTENT_MAX_W))
                                .child(content),
                        ),
                )),
        )
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let theme = Theme::of(cx).clone();
        self.settings_body(&theme, window, cx)
    }
}

/// The Shell's ways into the Settings page (#300): navigation, page changes, the
/// confirmation dialog, the keystroke interceptor and Home's first-run steps.
impl Shell {
    /// Open Settings at `page` (Torrents' Settings button, the first-run "Set up account",
    /// About > More..., the Library page).
    pub(crate) fn open_settings_at(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        self.settings.update(cx, |v, cx| v.open_at(page, cx));
        self.state
            .update(cx, |s, cx| s.navigate(crate::nav::Page::Settings, cx));
    }

    /// Open Settings > Torrents at `tab`.
    pub(crate) fn open_torrent_settings_at(&mut self, tab: TorrentTab, cx: &mut Context<Self>) {
        self.settings.update(cx, |v, _| {
            v.form.torrent_tab = tab;
            v.tor.clear_transient();
        });
        self.open_settings_at(SettingsPage::Torrents, cx);
    }

    /// Any page change: stop a recording, close the pickers and selects (#240).
    pub(crate) fn close_settings_overlays(&mut self, cx: &mut Context<Self>) {
        self.settings.update(cx, |v, cx| {
            v.close_settings_overlays(cx);
            v.select_open = None;
            cx.notify();
        });
    }

    /// Settings opened: load the stored values into the fields.
    pub(crate) fn load_settings_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings
            .update(cx, |v, cx| v.load_settings_fields(window, cx));
    }

    /// Settings left: save what is pending.
    pub(crate) fn leave_settings_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings
            .update(cx, |v, cx| v.leave_settings_fields(window, cx));
    }

    /// Esc on an open settings select. True when one closed.
    pub(crate) fn close_settings_select(&mut self, cx: &mut Context<Self>) -> bool {
        self.settings
            .update(cx, |v, cx| v.close_select_on_escape(cx))
    }

    /// Esc on the open font picker. True when it was open.
    pub(crate) fn close_settings_fonts(&mut self, cx: &mut Context<Self>) -> bool {
        self.settings
            .update(cx, |v, cx| v.close_fonts_on_escape(cx))
    }

    /// Keystrokes while a shortcut is being recorded (UI-21). True = consumed.
    pub(crate) fn record_shortcut_key(
        &mut self,
        keystroke: &gpui::Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        self.settings
            .update(cx, |v, cx| v.record_shortcut_key(keystroke, cx))
    }

    /// `Confirm::ResetSettings` was confirmed.
    pub(crate) fn reset_settings_page(
        &mut self,
        page: SettingsPage,
        tab: TorrentTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings
            .update(cx, |v, cx| v.reset_settings_page(page, tab, window, cx));
    }

    /// `Confirm::SwitchAccount` was confirmed (#243): log in, discarding the queued edits.
    pub(crate) fn switch_account(&mut self, cx: &mut Context<Self>) {
        self.settings.update(cx, |v, cx| {
            if let Some(token) = v.form.switch_token.take() {
                v.save_token_and_login(token, seiton_sync::QueuedEdits::Discard, cx);
            }
        });
    }

    /// `Confirm::SwitchAccount` was cancelled: forget the waiting token.
    pub(crate) fn forget_switch_token(&mut self, cx: &mut Context<Self>) {
        self.settings.update(cx, |v, _| v.form.switch_token = None);
    }

    /// The login in progress and its last error, for Home's first-run steps (#155).
    pub(crate) fn login_progress(&self, cx: &gpui::App) -> (bool, Option<String>) {
        let form = &self.settings.read(cx).form;
        (form.login_busy, form.login_error.clone())
    }

    /// SYNC-02: log in through the browser (Home's first-run steps).
    pub(crate) fn login_in_browser(&mut self, cx: &mut Context<Self>) {
        self.settings.update(cx, |v, cx| v.login_in_browser(cx));
    }

    /// Put the current settings back into the Settings fields after the setup helper changed them.
    pub(crate) fn sync_setup_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings
            .update(cx, |v, cx| v.sync_setup_fields(window, cx));
    }

    /// Requests from the Settings page.
    pub(crate) fn on_settings_event(&mut self, ev: &SettingsEvent, cx: &mut Context<Self>) {
        match ev {
            SettingsEvent::Confirm(confirm) => {
                self.confirm = Some(confirm.clone());
                cx.notify();
            }
            // Not a redraw: the Settings page draws again when `AppState` has them.
            SettingsEvent::WantAnime(ids) => self.want_anime(ids.iter().copied(), cx),
            SettingsEvent::LoginChanged => cx.notify(),
            SettingsEvent::OpenSetupHelper(tool) => self.open_setup_helper(*tool, cx),
        }
    }
}
