//! Settings (SET-*), split into pages with a sidebar (#36). Each page module returns its
//! [`Section`]s; this module draws the sidebar and the selected page. Shared rows, cards and
//! controls live in [`kit`].

mod about;
mod account;
mod appearance;
mod fields;
mod general;
mod import;
mod kit;
mod library;
mod list;
mod network;
mod playback;
mod reset;
mod shortcuts;
mod torrents;
mod validate;

use gpui::{
    Context, Div, ElementId, Entity, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, point, prelude::FluentBuilder as _,
    px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_ui::button::btn_ghost;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::search_field;
use seiton_ui::tabs::{tab, tab_bar};
use seiton_ui::theme::{Theme, layout, wash};
use seiton_ui::typography::ui_size;

pub(crate) use appearance::FontPicker;
pub(crate) use fields::{bind, bind_text_area};
use kit::{Section, matches, search_words};
pub(crate) use kit::{setting_row, settings_card};
pub(crate) use library::LibraryForm;
pub(crate) use shortcuts::ShortcutsState;
pub(crate) use torrents::TorSettingsForm;

use crate::shell::{Confirm, Shell};

/// Width of the settings page list.
const NAV_WIDTH: f32 = 196.0;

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
    Import,
    Shortcuts,
    About,
}

impl SettingsPage {
    pub const ALL: [SettingsPage; 11] = [
        SettingsPage::General,
        SettingsPage::Account,
        SettingsPage::Appearance,
        SettingsPage::List,
        SettingsPage::Library,
        SettingsPage::Playback,
        SettingsPage::Torrents,
        SettingsPage::Network,
        SettingsPage::Import,
        SettingsPage::Shortcuts,
        SettingsPage::About,
    ];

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
            SettingsPage::Import => "Import",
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
            SettingsPage::Torrents => Icon::Cloud,
            SettingsPage::Network => Icon::Sync,
            SettingsPage::Import => Icon::ArrowLeft,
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
    #[default]
    Discovery,
    Downloads,
    Clients,
    Filters,
    Cache,
}

impl TorrentTab {
    pub const ALL: [TorrentTab; 5] = [
        TorrentTab::Discovery,
        TorrentTab::Downloads,
        TorrentTab::Clients,
        TorrentTab::Filters,
        TorrentTab::Cache,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TorrentTab::Discovery => "Discovery",
            TorrentTab::Downloads => "Downloads",
            TorrentTab::Clients => "Clients",
            TorrentTab::Filters => "Filters",
            TorrentTab::Cache => "Cache",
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
    pub more: network::MoreForm,
    /// Inline messages and saved texts of the auto-saving fields.
    pub fields: fields::FieldState,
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
            more: network::MoreForm::new(window, cx),
            fields: Default::default(),
        }
    }
}

fn nav_row(theme: &Theme, page: SettingsPage, active: bool) -> gpui::Stateful<Div> {
    let text = theme.text;
    div()
        .id(ElementId::from(SharedString::from(format!(
            "settings-nav-{page:?}"
        ))))
        .h(px(30.0))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .text_size(ui_size(layout::TEXT_BODY))
        .cursor_pointer()
        .text_color(if active { text } else { theme.text_muted })
        .when(active, |el| {
            el.bg(theme.selected_bg())
                .font_weight(gpui::FontWeight::MEDIUM)
        })
        .when(!active, |el| {
            el.hover(move |s| s.bg(wash(0.06)).text_color(text))
        })
        .child(icon(page.glyph()).text_color(if active { text } else { theme.text_muted }))
        .child(div().flex_1().min_w_0().truncate().child(page.label()))
}

impl Shell {
    /// Open Settings at `page` (Torrents' Settings button, the first-run "Set up account").
    pub(crate) fn open_settings_at(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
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
        if self.pages.settings.page != page {
            self.commit_settings_fields(window, cx);
            self.pages.settings.page = page;
            self.select_open = None;
            self.scroll.set_offset(point(px(0.0), px(0.0)));
        }
        cx.notify();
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
            SettingsPage::Import => self.settings_import(theme, cx),
            SettingsPage::Shortcuts => self.settings_shortcuts(theme, cx),
            SettingsPage::About => self.settings_about(theme, cx),
        }
    }

    fn torrent_tabs(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let current = self.pages.settings.torrent_tab;
        tab_bar().children(TorrentTab::ALL.map(|t| {
            tab(theme, t.label(), t == current)
                .id(ElementId::from(SharedString::from(format!(
                    "settings-tor-tab-{t:?}"
                ))))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.commit_settings_fields(window, cx);
                    this.pages.settings.torrent_tab = t;
                    this.select_open = None;
                    this.pages.torrents.open = None;
                    cx.notify();
                }))
        }))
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
        let nav = div()
            .w(px(NAV_WIDTH))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .pr(px(16.0))
            .child(div().pb(px(8.0)).child(search_field(theme, &search)))
            .children(SettingsPage::ALL.map(|p| {
                nav_row(theme, p, words.is_empty() && p == page).on_click(
                    cx.listener(move |this, _, window, cx| this.show_settings_page(p, window, cx)),
                )
            }));

        let content = if words.is_empty() {
            let tab = self.pages.settings.torrent_tab;
            let title = div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_TITLE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(page.label()),
                )
                .when(reset::resettable(page, tab), |el| {
                    el.child(
                        btn_ghost(theme, "Reset to defaults")
                            .id("settings-reset-page")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm = Some(Confirm::ResetSettings { page, tab });
                                cx.notify();
                            })),
                    )
                });
            let mut content = div()
                .flex()
                .flex_col()
                .gap(px(20.0))
                .pb(px(24.0))
                .child(title);
            if page == SettingsPage::Torrents {
                content = content.child(self.torrent_tabs(theme, cx));
            }
            let sections = self.settings_sections(page, theme, window, cx);
            content.children(sections.into_iter().filter_map(|s| s.render(theme, &[])))
        } else {
            self.settings_search_results(&words, theme, window, cx)
                .pb(px(24.0))
        };

        div().size_full().flex().flex_row().child(nav).child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(seiton_ui::scroll::scroll_column(
                    "settings-scroll",
                    &self.scroll,
                    div().pr(px(12.0)).child(content),
                )),
        )
    }
}
