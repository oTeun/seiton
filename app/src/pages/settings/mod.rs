//! Settings (SET-*), split into pages with a sidebar (#36). Each page module returns its
//! [`Section`]s; this module draws the sidebar and the selected page. Shared rows, cards and
//! controls live in [`kit`].

mod about;
mod account;
mod appearance;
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
mod torrents;
mod validate;

use std::collections::HashSet;

use gpui::{
    Context, Div, ElementId, Entity, InteractiveElement as _, ParentElement as _, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, point,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_ui::button::icon_button;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::search_field;
use seiton_ui::menu::{float, menu_heading, menu_row, popover_card};
use seiton_ui::tabs::{underline_bar, underline_tab};
use seiton_ui::theme::{Theme, ink, layout, wash};
use seiton_ui::typography::ui_size;

pub(crate) use appearance::FontPicker;
pub(crate) use color_picker::ColorPicker;
pub(crate) use fields::{bind, bind_text_area};
use kit::{Section, matches, search_words};
pub(crate) use kit::{segmented, setting_row, settings_card};
pub(crate) use library::LibraryForm;
pub(crate) use shortcuts::ShortcutsState;
pub(crate) use torrents::TorSettingsForm;

use crate::pages::section_title;
use crate::shell::{Confirm, Shell};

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
    /// Open Advanced folds, by key (see `Shell::fold_trigger`).
    pub folds: HashSet<&'static str>,
}

impl SettingsForm {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let username = super::text_field(window, cx, "AniList username");
        bind(
            window,
            cx,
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
        .child(icon(page.glyph()).size(px(14.0)).text_color(if active {
            text
        } else {
            theme.text_faint
        }))
        .child(div().flex_1().min_w_0().truncate().child(page.label()))
}

impl Shell {
    /// Open Settings at `page` (Torrents' Settings button, the first-run "Set up account").
    pub(crate) fn open_settings_at(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        // About dialog > More... gets here while already on Settings, where neither the page
        // change nor `show_settings_page` runs: stop a shortcut recording here too (#240).
        self.close_settings_overlays(cx);
        // Not on the settings yet (or about to reload them): no text is pending.
        if self.pages.settings.page != page {
            self.pages.settings.page = page;
            self.select_open = None;
        }
        self.state
            .update(cx, |s, cx| s.navigate(crate::nav::Page::Settings, cx));
    }

    fn show_settings_page(
        &mut self,
        page: SettingsPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_settings_search(window, cx);
        self.close_settings_overlays(cx);
        if self.pages.settings.page != page {
            self.commit_settings_fields(window, cx);
            self.pages.settings.page = page;
            self.select_open = None;
            self.scroll.set_offset(point(px(0.0), px(0.0)));
        }
        cx.notify();
    }

    /// Stop shortcut recording (UI-21) and close the colour (UI-17) and font (UI-18) pickers.
    /// They belong to the settings page they opened on: left running, recording would bind
    /// the next key pressed anywhere in the app (#240).
    pub(crate) fn close_settings_overlays(&mut self, cx: &mut Context<Self>) {
        self.pages.shortcuts.stop();
        self.pages.fonts.open = false;
        if self.pages.colors.is_open() {
            self.close_color_picker(cx);
        }
    }

    fn clear_settings_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let search = self.pages.settings.search.clone();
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
        if let Some(tab) = tab {
            self.pages.settings.torrent_tab = tab;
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
                        s.scan_library(false, cx);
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
        self.pages
            .settings
            .username
            .update(cx, |i, cx| i.set_value(user, window, cx));
        self.pages.settings.more.sync_from(&s, window, cx);
        self.pages
            .list
            .sync_links(&s.list.external_links, window, cx);
        self.pages.library_settings.sync_from(&s, window, cx);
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
                let tab = self.pages.settings.torrent_tab;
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
        let current = self.pages.settings.torrent_tab;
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
                    this.pages.settings.torrent_tab = t;
                    this.select_open = None;
                    this.pages.tor_settings.open = None;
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
        let current = self.pages.settings.page;
        let sum = account::sync_summary(self.state.read(cx));
        let mut groups = div().flex().flex_col().gap(px(20.0));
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
            .py(px(18.0))
            .border_r_1()
            .border_color(theme.border)
            .child(self.settings_account_card(theme, cx))
            .child(search_field(theme, search))
            .child(groups)
    }

    /// Title and the ⋯ menu with "Reset to defaults…" of the open page.
    fn settings_header(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let (page, tab) = (self.pages.settings.page, self.pages.settings.torrent_tab);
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
                                this.confirm = Some(Confirm::ResetSettings { page, tab });
                                cx.notify();
                            })),
                    );
                el.child(
                    div()
                        .relative()
                        .flex_none()
                        .child(
                            icon_button(theme, Icon::More, true)
                                .size(px(30.0))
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
                                36.0,
                                Shell::dismiss_select(cx),
                            )))
                        }),
                )
            })
    }

    pub(crate) fn settings_body(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let page = self.pages.settings.page;
        let search = self.pages.settings.search.clone();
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
