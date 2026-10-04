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
mod shortcuts;
mod torrents;
mod validate;

use gpui::{
    Context, Div, ElementId, Entity, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, point, prelude::FluentBuilder as _,
    px,
};
use gpui_base::input::InputState;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::tabs::{tab, tab_bar};
use seiton_ui::theme::{Theme, layout, wash};
use seiton_ui::typography::ui_size;

pub(crate) use appearance::FontPicker;
pub(crate) use fields::{bind, bind_text_area};
use kit::Section;
pub(crate) use kit::{setting_row, settings_card};
pub(crate) use library::LibraryForm;
pub(crate) use shortcuts::ShortcutsState;
pub(crate) use torrents::TorSettingsForm;

use crate::shell::Shell;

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
        Self {
            page: SettingsPage::default(),
            torrent_tab: TorrentTab::default(),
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
        if self.pages.settings.page != page {
            self.commit_settings_fields(window, cx);
            self.pages.settings.page = page;
            self.select_open = None;
            self.scroll.set_offset(point(px(0.0), px(0.0)));
        }
        cx.notify();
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
        let nav = div()
            .w(px(NAV_WIDTH))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .pr(px(16.0))
            .children(SettingsPage::ALL.map(|p| {
                nav_row(theme, p, p == page).on_click(
                    cx.listener(move |this, _, window, cx| this.show_settings_page(p, window, cx)),
                )
            }));

        let mut content = div().flex().flex_col().gap(px(20.0)).pb(px(24.0)).child(
            div()
                .text_size(ui_size(layout::TEXT_TITLE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(page.label()),
        );
        if page == SettingsPage::Torrents {
            content = content.child(self.torrent_tabs(theme, cx));
        }
        let sections = self.settings_sections(page, theme, window, cx);
        content = content.children(sections.into_iter().filter_map(|s| s.render(theme, &[])));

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
