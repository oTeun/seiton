//! Settings > Torrents (SET-TOR-01..03, SET-ADV-02 torrent part, DATA-07 torrent part): one
//! page with the usual settings and a block for the chosen client (#437), each with an Advanced
//! fold for the rest (11). The torrent caches (11.6) are cleared under Network & Storage.
//! Everything saves as it changes; text fields when Enter is pressed or they lose focus (#36).

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use gpui::{
    AnyElement, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas,
    div, px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_torrent::TorrentSettings;
use seiton_torrent::download::DownloadTarget;
use seiton_torrent::model::FeedSource;
use seiton_torrent::settings::{
    BuiltinProxyKind, BuiltinSettings, ClientKind, ExternalMode, QueueStart,
};
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::{Theme, ink, layout};
use seiton_ui::toggle::toggle_switch;
use seiton_ui::typography::ui_size;

use super::SettingsView;
use super::fields::prompt_path;
use super::kit::Section;
use super::proxy::{ProxyEdit, ProxyForm};
use super::{bind, validate};
use crate::pages::text_field;
use crate::pages::torrents::{caption, read_input, select_box, set_input};
use crate::torrent_service::{BUILTIN_PROXY_SECRET, QBT_SECRET, TRANSMISSION_SECRET};

/// The Advanced folds of the page's blocks, in page order (see `SettingsView::fold_trigger`):
/// the general settings, then the client's own.
pub(super) const ADVANCED: [&str; 2] = [GENERAL_ADVANCED, CLIENT_ADVANCED];
const GENERAL_ADVANCED: &str = "tor-advanced";
const CLIENT_ADVANCED: &str = "tor-client-advanced";

#[derive(Clone)]
pub struct TorSettingsForm {
    custom_name: Entity<InputState>,
    custom_url: Entity<InputState>,
    app_path: Entity<InputState>,
    app_args: Entity<InputState>,
    subfolder_template: Entity<InputState>,
    qbt_host: Entity<InputState>,
    qbt_port: Entity<InputState>,
    qbt_user: Entity<InputState>,
    qbt_pass: Entity<InputState>,
    qbt_category: Entity<InputState>,
    /// What is typed after the + of the list in `adding`.
    chip_new: Entity<InputState>,
    adding: Option<ChipList>,
    qbt_path: Entity<InputState>,
    tr_host: Entity<InputState>,
    tr_port: Entity<InputState>,
    tr_user: Entity<InputState>,
    tr_pass: Entity<InputState>,
    tr_path: Entity<InputState>,
    /// The built-in client's numbers; empty is "Automatic" (port) or "No limit" (limits, ratio).
    bi_port: Entity<InputState>,
    bi_down: Entity<InputState>,
    bi_up: Entity<InputState>,
    bi_seed: Entity<InputState>,
    bi_proxy: ProxyForm,
    qbt_test: Option<String>,
    tr_test: Option<String>,
    message: Option<String>,
    /// The client executables found on this computer (#285, TOR-13), looked up when the page
    /// opens, shown when no path is typed.
    qbt_found: Option<String>,
    tr_found: Option<String>,
    /// Open select popover (key), as in `select_box`.
    pub open: Option<String>,
    /// Scroll to this Advanced fold the next time it is drawn (see `scroll_here`).
    reveal: Rc<Cell<Option<&'static str>>>,
}

/// A list of words edited as chips.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChipList {
    Groups,
    Never,
    QbtTags,
}

impl ChipList {
    fn id(self) -> &'static str {
        match self {
            Self::Groups => "st-groups",
            Self::Never => "st-never",
            Self::QbtTags => "st-qbt-tags",
        }
    }

    /// The words, separated by commas.
    fn of(self, s: &TorrentSettings) -> String {
        match self {
            Self::Groups => s.automatic.wishes.groups.join(","),
            Self::Never => s.automatic.wishes.never.join(","),
            Self::QbtTags => s.clients.qbittorrent.tags.clone(),
        }
    }

    fn set(self, s: &mut TorrentSettings, words: String) {
        match self {
            Self::Groups => s.automatic.wishes.groups = validate::split_tags(&words),
            Self::Never => s.automatic.wishes.never = validate::split_tags(&words),
            Self::QbtTags => s.clients.qbittorrent.tags = words,
        }
    }
}

pub(super) fn masked(
    window: &mut Window,
    cx: &mut Context<SettingsView>,
    placeholder: &str,
) -> Entity<InputState> {
    use gpui::AppContext as _;
    let placeholder = placeholder.to_string();
    cx.new(|cx| {
        InputState::new(window, cx)
            .masked(true)
            .placeholder(placeholder)
    })
}

impl TorSettingsForm {
    pub fn clear_transient(&mut self) {
        self.message = None;
        self.open = None;
        self.adding = None;
    }

    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let f = Self {
            custom_name: text_field(window, cx, "Name"),
            custom_url: text_field(window, cx, "https://example.org/rss"),
            app_path: text_field(window, cx, "Path to executable"),
            app_args: text_field(window, cx, ""),
            subfolder_template: text_field(window, cx, "%romaji%"),
            qbt_host: text_field(window, cx, "127.0.0.1"),
            qbt_port: text_field(window, cx, "8080"),
            qbt_user: text_field(window, cx, "Username"),
            qbt_pass: masked(window, cx, "Password"),
            qbt_category: text_field(window, cx, "Category"),
            chip_new: text_field(window, cx, ""),
            adding: None,
            qbt_path: text_field(window, cx, "Auto-detected"),
            tr_host: text_field(window, cx, "127.0.0.1"),
            tr_port: text_field(window, cx, "9091"),
            tr_user: text_field(window, cx, "Username"),
            tr_pass: masked(window, cx, "Password"),
            tr_path: text_field(window, cx, "Auto-detected"),
            bi_port: text_field(window, cx, "Automatic"),
            bi_down: text_field(window, cx, "No limit"),
            bi_up: text_field(window, cx, "No limit"),
            bi_seed: text_field(window, cx, "No limit"),
            bi_proxy: ProxyForm::new(window, cx, SettingsView::edit_client_proxy),
            qbt_test: None,
            tr_test: None,
            message: None,
            qbt_found: None,
            tr_found: None,
            open: None,
            reveal: Default::default(),
        };
        f.bind_all(window, cx);
        f
    }

    /// Every field saves itself (#36).
    fn bind_all(&self, window: &mut Window, cx: &mut Context<SettingsView>) {
        bind(
            window,
            cx,
            "Application path",
            &self.app_path,
            validate::optional_file,
            |this, v, _, cx| this.tor_set(cx, |s| s.download.external.path = v),
        );
        bind(
            window,
            cx,
            "Extra arguments",
            &self.app_args,
            validate::trimmed,
            |this, v, _, cx| this.tor_set(cx, |s| s.download.external.extra_args = v),
        );
        bind(
            window,
            cx,
            "Subfolder template",
            &self.subfolder_template,
            validate::trimmed,
            |this, v, _, cx| {
                this.tor_set(cx, |s| {
                    s.download.subfolder_template = if v.is_empty() { "%romaji%".into() } else { v }
                })
            },
        );
        bind(
            window,
            cx,
            "qBittorrent host",
            &self.qbt_host,
            validate::host,
            |this, v, _, cx| this.tor_set(cx, |s| s.clients.qbittorrent.host = v),
        );
        bind(
            window,
            cx,
            "qBittorrent port",
            &self.qbt_port,
            validate::port,
            |this, v, _, cx| this.tor_set(cx, |s| s.clients.qbittorrent.port = v),
        );
        bind(
            window,
            cx,
            "qBittorrent username",
            &self.qbt_user,
            validate::trimmed,
            |this, v, _, cx| this.tor_set(cx, |s| s.clients.qbittorrent.username = v),
        );
        bind(
            window,
            cx,
            "qBittorrent category",
            &self.qbt_category,
            validate::trimmed,
            |this, v, _, cx| this.tor_set(cx, |s| s.clients.qbittorrent.category = v),
        );
        cx.subscribe_in(
            &self.chip_new,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.add_chips(true, window, cx),
                InputEvent::Blur => this.add_chips(false, window, cx),
                _ => {}
            },
        )
        .detach();
        bind(
            window,
            cx,
            "qBittorrent executable",
            &self.qbt_path,
            validate::optional_file,
            |this, v, _, cx| this.tor_set(cx, |s| s.clients.qbittorrent.path = v),
        );
        bind(
            window,
            cx,
            "qBittorrent password",
            &self.qbt_pass,
            validate::raw,
            |this, v, window, cx| this.store_client_password(QBT_SECRET, v, window, cx),
        );
        bind(
            window,
            cx,
            "Transmission host",
            &self.tr_host,
            validate::host,
            |this, v, _, cx| this.tor_set(cx, |s| s.clients.transmission.host = v),
        );
        bind(
            window,
            cx,
            "Transmission port",
            &self.tr_port,
            validate::port,
            |this, v, _, cx| this.tor_set(cx, |s| s.clients.transmission.port = v),
        );
        bind(
            window,
            cx,
            "Transmission username",
            &self.tr_user,
            validate::trimmed,
            |this, v, _, cx| this.tor_set(cx, |s| s.clients.transmission.username = v),
        );
        bind(
            window,
            cx,
            "Transmission executable",
            &self.tr_path,
            validate::optional_file,
            |this, v, _, cx| this.tor_set(cx, |s| s.clients.transmission.path = v),
        );
        bind(
            window,
            cx,
            "Transmission password",
            &self.tr_pass,
            validate::raw,
            |this, v, window, cx| this.store_client_password(TRANSMISSION_SECRET, v, window, cx),
        );
        bind(
            window,
            cx,
            "Port",
            &self.bi_port,
            validate::optional_port,
            |this, v, _, cx| this.tor_set(cx, |s| s.clients.builtin.listen_port = v),
        );
        bind(
            window,
            cx,
            "Download limit",
            &self.bi_down,
            parse_limit_mib,
            |this, v, window, cx| {
                this.tor_set(cx, |s| s.clients.builtin.down_limit_kib = v);
                if v == 0 {
                    let input = this.tor.bi_down.clone();
                    set_input(&input, "", window, cx);
                }
            },
        );
        bind(
            window,
            cx,
            "Upload limit",
            &self.bi_up,
            parse_limit_mib,
            |this, v, window, cx| {
                this.tor_set(cx, |s| s.clients.builtin.up_limit_kib = v);
                if v == 0 {
                    let input = this.tor.bi_up.clone();
                    set_input(&input, "", window, cx);
                }
            },
        );
        bind(
            window,
            cx,
            "Seeding ratio",
            &self.bi_seed,
            parse_seed_ratio,
            |this, v, _, cx| this.tor_set(cx, |s| s.clients.builtin.seed_ratio_percent = v),
        );
    }
}

impl SettingsView {
    /// Load the torrent settings into the fields (Settings page opened).
    pub(crate) fn sync_torrent_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (s, secrets, qbt_found, tr_found) = self.state.update(cx, |st, _| {
            st.refresh_torrent_settings();
            let svc = &st.services.torrents;
            let found = |kind| {
                svc.found_client(kind)
                    .map(|p| p.to_string_lossy().into_owned())
            };
            (
                st.torrent.settings.clone(),
                svc.client_secrets(),
                found(ClientKind::QBittorrent),
                found(ClientKind::Transmission),
            )
        });
        self.tor.qbt_found = qbt_found;
        self.tor.tr_found = tr_found;
        let f = &self.tor;
        let p = &s.clients.builtin.proxy;
        let password = &*secrets.builtin_proxy_password;
        let values = (&*p.host, p.port, &*p.username, password);
        f.bi_proxy.set(values, window, cx);
        let pairs = [
            (&f.app_path, s.download.external.path.clone()),
            (&f.app_args, s.download.external.extra_args.clone()),
            (&f.subfolder_template, s.download.subfolder_template.clone()),
            (&f.qbt_host, s.clients.qbittorrent.host.clone()),
            (&f.qbt_port, s.clients.qbittorrent.port.to_string()),
            (&f.qbt_user, s.clients.qbittorrent.username.clone()),
            (&f.qbt_category, s.clients.qbittorrent.category.clone()),
            (&f.qbt_path, s.clients.qbittorrent.path.clone()),
            (&f.tr_host, s.clients.transmission.host.clone()),
            (&f.tr_port, s.clients.transmission.port.to_string()),
            (&f.tr_user, s.clients.transmission.username.clone()),
            (&f.tr_path, s.clients.transmission.path.clone()),
            (
                &f.bi_port,
                unless_zero(u32::from(s.clients.builtin.listen_port)),
            ),
            (
                &f.bi_down,
                format_limit_mib(s.clients.builtin.down_limit_kib),
            ),
            (&f.bi_up, format_limit_mib(s.clients.builtin.up_limit_kib)),
            (
                &f.bi_seed,
                format_seed_ratio(s.clients.builtin.seed_ratio_percent),
            ),
        ];
        let pairs: Vec<_> = pairs.into_iter().map(|(e, v)| (e.clone(), v)).collect();
        for (e, v) in pairs {
            set_input(&e, v, window, cx);
        }
    }

    fn tor_set(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut TorrentSettings)) {
        self.state.update(cx, |s, _| s.update_torrent_settings(f));
        cx.notify();
    }

    fn tor_toggle(
        &mut self,
        theme: &Theme,
        key: &'static str,
        on: bool,
        set: fn(&mut TorrentSettings, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        toggle_switch(theme, key, on)
            .id(ElementId::from(SharedString::from(format!("{key}-sw"))))
            .on_click(cx.listener(move |this, _, _, cx| this.tor_set(cx, |s| set(s, !on))))
            .into_any_element()
    }

    fn tor_message(&mut self, m: impl Into<String>, cx: &mut Context<Self>) {
        self.tor.message = Some(m.into());
        cx.notify();
    }

    /// The + of a list: a field for what to add.
    fn start_chip(&mut self, list: ChipList, window: &mut Window, cx: &mut Context<Self>) {
        self.tor.adding = Some(list);
        let input = self.tor.chip_new.clone();
        set_input(&input, "", window, cx);
        input.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    /// Add what was typed, and stay for the next one while `more`.
    fn add_chips(&mut self, more: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(list) = self.tor.adding else {
            return;
        };
        let input = self.tor.chip_new.clone();
        let typed = read_input(&input, cx);
        if typed.is_empty() || !more {
            self.tor.adding = None;
        }
        if !typed.is_empty() {
            self.tor_set(cx, |s| list.set(s, validate::add_tags(&list.of(s), &typed)));
            set_input(&input, "", window, cx);
        }
        cx.notify();
    }

    /// A list as removable chips, then a + for one more.
    fn chips(
        &self,
        theme: &Theme,
        s: &TorrentSettings,
        list: ChipList,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = list.id();
        let chips = validate::split_tags(&list.of(s))
            .into_iter()
            .enumerate()
            .map(|(i, name)| {
                let removed = name.clone();
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .pl(px(10.0))
                    .pr(px(6.0))
                    .h(ui_size(26.0))
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border_strong)
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .child(name)
                    .child(
                        seiton_ui::focus::control(div(), theme)
                            .id((id, i))
                            .role(gpui::Role::Button)
                            .aria_label(SharedString::from(format!("Remove {removed}")))
                            .p(px(2.0))
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|s| s.bg(ink(0.10)))
                            .child(
                                icon(Icon::Close)
                                    .size(px(10.0))
                                    .text_color(theme.text_muted),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tor_set(cx, |s| {
                                    list.set(s, validate::remove_tag(&list.of(s), &removed));
                                });
                            })),
                    )
            });
        let row = div()
            .flex_1()
            .max_w(px(560.0))
            .flex()
            .flex_row()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap(px(8.0))
            .children(chips);
        if self.tor.adding == Some(list) {
            row.child(self.field(theme, &self.tor.chip_new, Some(160.0)))
        } else {
            row.child(
                icon_button(theme, Icon::Plus, true)
                    .id((id, usize::MAX))
                    .tooltip(text_tooltip("Add"))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.start_chip(list, window, cx)),
                    ),
            )
        }
        .into_any_element()
    }

    /// A typed password goes to the keyring and leaves the field.
    fn store_client_password(
        &mut self,
        account: &'static str,
        password: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if password.is_empty() {
            return;
        }
        let msg = match seiton_platform::secrets::save_secret(account, &password) {
            Ok(()) => "Password saved".to_string(),
            Err(e) => format!("Could not save password: {e}"),
        };
        let svc = &self.state.read(cx).services.torrents;
        svc.set_client_secrets(crate::torrent_service::load_secrets(&svc.settings()));
        let f = &self.tor;
        let input = if account == QBT_SECRET {
            f.qbt_pass.clone()
        } else {
            f.tr_pass.clone()
        };
        set_input(&input, "", window, cx);
        self.tor_message(msg, cx);
    }

    /// The built-in client's own proxy. Its password goes to the keyring; the service keeps it
    /// for this run.
    fn edit_client_proxy(&mut self, edit: ProxyEdit, cx: &mut Context<Self>) {
        match edit {
            ProxyEdit::Host(v) => self.tor_set(cx, |s| s.clients.builtin.proxy.host = v),
            ProxyEdit::Port(v) => self.tor_set(cx, |s| s.clients.builtin.proxy.port = v),
            ProxyEdit::Username(v) => self.tor_set(cx, |s| s.clients.builtin.proxy.username = v),
            ProxyEdit::Password(v) => {
                let svc = self.state.read(cx).services.torrents.clone();
                let mut secrets = svc.client_secrets();
                if secrets.builtin_proxy_password != v
                    && self.save_proxy_password(BUILTIN_PROXY_SECRET, &v, cx)
                {
                    secrets.builtin_proxy_password = v;
                    svc.set_client_secrets(secrets);
                }
            }
        }
    }

    fn add_custom_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let f = &self.tor;
        let (name_e, url_e) = (f.custom_name.clone(), f.custom_url.clone());
        let name = read_input(&name_e, cx);
        let url = match validate::http_url(&read_input(&url_e, cx)) {
            Ok(url) => url,
            Err(e) => {
                self.set_field_error(url_e.entity_id(), Some(e), cx);
                return;
            }
        };
        self.set_field_error(url_e.entity_id(), None, cx);
        let sources = self.state.read(cx).torrent.sources.clone();
        let n = (1..)
            .find(|n| !sources.iter().any(|s| s.id == format!("custom:{n}")))
            .unwrap_or(1);
        let (latest, search) = if url.contains("%title%") {
            (url.replace("%title%", ""), Some(url.clone()))
        } else {
            (url.clone(), None)
        };
        let source = FeedSource {
            id: format!("custom:{n}"),
            name: if name.is_empty() {
                seiton_torrent::util::url_host(&url)
            } else {
                name
            },
            kind: None,
            latest_url: latest,
            search_url: search,
            enabled: true,
            builtin: false,
            position: 100 + n,
        };
        self.state.update(cx, |s, _| {
            s.services.torrents.save_source(source);
            s.refresh_torrent_settings();
        });
        set_input(&name_e, "", window, cx);
        set_input(&url_e, "", window, cx);
        cx.notify();
    }

    fn clear_client_password(&mut self, account: &'static str, cx: &mut Context<Self>) {
        let msg = match seiton_platform::secrets::save_secret(account, "") {
            Ok(()) => "Password removed from the keyring.".to_string(),
            Err(e) => format!("Could not remove the password: {e}"),
        };
        let svc = &self.state.read(cx).services.torrents;
        svc.set_client_secrets(crate::torrent_service::load_secrets(&svc.settings()));
        self.tor_message(msg, cx);
    }

    fn test_client(&mut self, kind: ClientKind, window: &mut Window, cx: &mut Context<Self>) {
        // Test what is typed: save pending fields first.
        self.commit_settings_fields(window, cx);
        let svc = self.state.read(cx).services.torrents.clone();
        let slot = move |this: &mut SettingsView, v: Option<String>| match kind {
            ClientKind::QBittorrent => this.tor.qbt_test = v,
            _ => this.tor.tr_test = v,
        };
        slot(self, Some("Testing\u{2026}".into()));
        let probe = svc.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move { svc.test_client(kind).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            // #285: downloads waiting for the client go on now.
            if matches!(r, Ok(Ok(_))) {
                probe.client_reachable(kind);
            }
            let _ = this.update(cx, |this, cx| {
                slot(
                    this,
                    Some(match r {
                        Ok(Ok(v)) => format!("Connected: {v}"),
                        Ok(Err(e)) => e,
                        Err(e) => e.to_string(),
                    }),
                );
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Settings > Torrents (11): what decides whether and where something downloads, then the
    /// chosen client's own settings in a block of their own (#437).
    pub(super) fn torrents_page(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Vec<Section> {
        let (s, sources) = {
            let t = &self.state.read(cx).torrent;
            (t.settings.clone(), t.sources.clone())
        };
        let page = Section::new("")
            .when_some(self.tor.message.clone(), |p, m| p.notice(caption(theme, m)))
            .row(
                theme,
                "Download new episodes automatically",
                "",
                self.tor_toggle(
                    theme,
                    "st-automatic",
                    s.automatic.enabled,
                    |s, v| s.automatic.enabled = v,
                    cx,
                ),
            )
            .found_by("automatic downloads schedule");
        let page = self.wishes_rows(page, theme, &s, cx);
        let page = self.search_on_row(page, theme, &s, &sources, cx);
        let page = self.download_to_row(page, theme, &s, cx);
        // Last: the block below is about the client picked here.
        let page = self.client_row(page, theme, &s, cx);

        let more = self.download_rows(Section::new(""), theme, &s, cx);
        let more = self.custom_feed_rows(more, theme, &sources, cx);
        let (open, trigger) = self.fold_trigger(GENERAL_ADVANCED, cx);
        let trigger = trigger.relative().child(self.scroll_here(GENERAL_ADVANCED));
        let page = page
            .advanced_rows(more)
            .fold(open, "Advanced", None, trigger);
        vec![page, self.client_block(theme, &s, cx)]
    }

    /// Everything that only concerns the chosen client, under its name (#437).
    fn client_block(
        &mut self,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        let client = s.download.client;
        let block = Section::new(client.label());
        let (block, more) = match client {
            ClientKind::Builtin => (
                self.builtin_rows(block, theme, s, cx),
                self.builtin_network_rows(theme, s, cx),
            ),
            ClientKind::QBittorrent => (
                self.qbt_connection(block, theme, s, cx),
                self.qbt_rows(theme, s, cx),
            ),
            ClientKind::Transmission => {
                return self.transmission_connection(block, theme, s, cx);
            }
            ClientKind::External => return self.external_rows(block, theme, s, cx),
        };
        let (open, trigger) = self.fold_trigger(CLIENT_ADVANCED, cx);
        let trigger = trigger.relative().child(self.scroll_here(CLIENT_ADVANCED));
        block
            .advanced_rows(more)
            .fold(open, "Advanced", None, trigger)
    }

    /// Scrolls the page to its parent once, after [`TorSettingsForm::reveal`] was set to `fold`.
    fn scroll_here(&self, fold: &'static str) -> impl gpui::IntoElement + use<> {
        let (reveal, scroll) = (self.tor.reveal.clone(), self.scroll.clone());
        canvas(
            move |bounds, window, _| {
                if reveal.get() == Some(fold) {
                    reveal.set(None);
                    let mut offset = scroll.offset();
                    offset.y -= bounds.top() - scroll.bounds().top() - px(layout::SPACE_2XL);
                    scroll.set_offset(offset);
                    // This frame is laid out at the old offset.
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// Open these Advanced folds, and scroll to the first when `reveal`.
    pub(super) fn open_torrent_advanced(&mut self, folds: &[&'static str], reveal: bool) {
        self.form.folds.extend(folds);
        self.tor
            .reveal
            .set(folds.first().copied().filter(|_| reveal));
    }

    /// Where releases are searched for (11.1). Defaults to AnimeTosho (Decisions 21).
    fn search_on_row(
        &mut self,
        section: Section,
        theme: &Theme,
        s: &TorrentSettings,
        sources: &[FeedSource],
        cx: &mut Context<Self>,
    ) -> Section {
        let source_sel = select_box(
            theme,
            self.tor.open.as_deref(),
            "st-search-source",
            260.0,
            &s.discovery.search_source_id,
            sources
                .iter()
                .filter(|s| s.search_url.is_some() || s.id == "subsplease")
                .map(|s| (s.id.clone(), s.name.clone().into()))
                .collect(),
            |this, v, _, cx| this.tor_set(cx, |s| s.discovery.search_source_id = v),
            cx,
        );
        section
            .row(
                theme,
                "Search on",
                "",
                div()
                    .id("st-search-on")
                    .tooltip(text_tooltip(
                        "Third-party sites, not hosted or verified by Seiton.",
                    ))
                    .child(source_sel)
                    .into_any_element(),
            )
            .found_by("feed rss source site nyaa animetosho subsplease")
    }

    /// Which client downloads (11.4).
    fn client_row(
        &mut self,
        section: Section,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        let client = s.download.client;
        let client_sel = select_box(
            theme,
            self.tor.open.as_deref(),
            "st-client",
            260.0,
            &client,
            ClientKind::ALL
                .iter()
                .map(|k| {
                    // The others cannot be told which part to fetch first (#399).
                    let streams = cfg!(feature = "stream-playback") && *k == ClientKind::Builtin;
                    let label = if streams {
                        SharedString::from(format!("{} \u{b7} plays while downloading", k.label()))
                    } else {
                        SharedString::from(k.label())
                    };
                    (*k, label)
                })
                .collect(),
            |this, v, _, cx| this.tor_set(cx, |s| s.download.client = v),
            cx,
        );
        section
            .row(theme, "BitTorrent client", "", client_sel)
            .found_by("built-in qbittorrent transmission external app")
    }

    /// The releases to take (#438); a show can have its own (the star).
    fn wishes_rows(
        &mut self,
        section: Section,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        let saved = &s.automatic.wishes.quality;
        let quality = select_box(
            theme,
            self.tor.open.as_deref(),
            "st-quality",
            260.0,
            saved,
            quality_choices(saved),
            |this, v, _, cx| this.tor_set(cx, |s| s.automatic.wishes.quality = v),
            cx,
        );
        section
            .row(
                theme,
                "Groups",
                "",
                self.chips(theme, s, ChipList::Groups, cx),
            )
            .found_by("release group fansub prefer")
            .row(theme, "Quality", "", quality)
            .found_by("resolution 1080p 720p")
            .row(
                theme,
                "Never",
                "",
                self.chips(theme, s, ChipList::Never, cx),
            )
            .found_by("skip words hevc exclude")
    }

    /// Feeds the user added themselves (11.1).
    fn custom_feed_rows(
        &mut self,
        mut section: Section,
        theme: &Theme,
        sources: &[FeedSource],
        cx: &mut Context<Self>,
    ) -> Section {
        for src in sources.iter().filter(|s| !s.builtin) {
            let id = src.id.clone();
            section = section.row(
                theme,
                &src.name,
                src.search_url.as_deref().unwrap_or(&src.latest_url),
                btn_ghost(theme, "Remove")
                    .id(ElementId::from(SharedString::from(format!("st-rm-{id}"))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |s, _| {
                            s.services.torrents.delete_source(&id);
                            s.refresh_torrent_settings();
                        });
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        section
            .stacked(
                theme,
                "Add custom feed",
                "",
                div()
                    .id("st-custom-feed")
                    .flex_1()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(layout::SPACE_SM))
                    .tooltip(text_tooltip("RSS URL; include %title% to enable search."))
                    .child(self.field(theme, &self.tor.custom_name, Some(140.0)))
                    .child(self.field(theme, &self.tor.custom_url, None))
                    .child(btn_ghost(theme, "Add").id("st-add-feed").on_click(
                        cx.listener(|this, _, window, cx| this.add_custom_source(window, cx)),
                    ))
                    .into_any_element(),
            )
            .found_by("rss url")
    }

    /// When downloads start, and the folder made for an anime (11.2).
    fn download_rows(
        &mut self,
        section: Section,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        // #285: one queue; it starts by itself or when Start is pressed.
        let queue_start_sel = select_box(
            theme,
            self.tor.open.as_deref(),
            "st-queue-start",
            200.0,
            &s.download.queue_start,
            vec![
                (QueueStart::Immediately, "Right away".into()),
                (QueueStart::Manual, "Manually".into()),
            ],
            |this, v, _, cx| this.tor_set(cx, |s| s.download.queue_start = v),
            cx,
        );
        // A library folder always gets one.
        let folders = &self.state.read(cx).settings.library.folders;
        let other_folder = matches!(
            DownloadTarget::of(&s.download, folders),
            DownloadTarget::Folder(_)
        );
        section
            .row(theme, "Start downloads", "", queue_start_sel)
            .found_by("queue hold manual")
            .when(other_folder, |el| {
                el.row(
                    theme,
                    "Create anime subfolder",
                    "",
                    self.tor_toggle(
                        theme,
                        "st-subfolder",
                        s.download.create_subfolder,
                        |s, v| s.download.create_subfolder = v,
                        cx,
                    ),
                )
            })
            .row(
                theme,
                "Subfolder template",
                "",
                div()
                    .id("st-template")
                    .flex_1()
                    .max_w(px(560.0))
                    .flex()
                    .tooltip(text_tooltip(
                        "Variables: %title%, %romaji%, %english%, %native%, %year%.",
                    ))
                    .child(self.field(theme, &self.tor.subfolder_template, None))
                    .into_any_element(),
            )
    }

    /// "Download to": the library folders, any other folder, or what the client does (14.3).
    fn download_to_row(
        &mut self,
        section: Section,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        let folders = self.state.read(cx).settings.library.folders.clone();
        let current = DownloadTarget::of(&s.download, &folders);
        let mut options: Vec<(Option<DownloadTarget>, SharedString)> = folders
            .into_iter()
            .map(|f| (folder_label(&f), DownloadTarget::Library(f)))
            .map(|(label, target)| (Some(target), label))
            .collect();
        if let DownloadTarget::Folder(f) = &current {
            options.push((Some(current.clone()), folder_label(f)));
        }
        options.push((None, "Other folder\u{2026}".into()));
        options.push((
            Some(DownloadTarget::ClientDefault),
            "Client's default".into(),
        ));
        let target_sel = select_box(
            theme,
            self.tor.open.as_deref(),
            "st-download-to",
            320.0,
            &Some(current),
            options,
            |this, v: Option<DownloadTarget>, _, cx| match v {
                Some(target) => this.tor_set(cx, |s| target.save(&mut s.download)),
                None => this.pick_download_folder(cx),
            },
            cx,
        );
        section
            .row(theme, "Download to", "", target_sel)
            .found_by("anime folder library other default location path")
    }

    fn pick_download_folder(&mut self, cx: &mut Context<Self>) {
        let picked = prompt_path(true, cx);
        cx.spawn(async move |this, cx| {
            let Some(folder) = picked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.tor_set(cx, |s| DownloadTarget::Folder(folder).save(&mut s.download))
            });
        })
        .detach();
    }

    /// "Start automatically" (#285): off, downloads wait until the client runs.
    fn start_client_row(
        &mut self,
        section: Section,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        section
            .row(
                theme,
                "Start automatically",
                "",
                self.tor_toggle(
                    theme,
                    "st-start-client",
                    s.download.start_client,
                    |s, v| s.download.start_client = v,
                    cx,
                ),
            )
            .found_by("launch executable")
    }

    /// The built-in client (15.6, #361): limits, seeding and its proxy.
    fn builtin_rows(
        &mut self,
        section: Section,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        const BUILTIN_FIELD_W: f32 = 160.0;
        let f = self.tor.clone();
        let b = &s.clients.builtin;
        let proxy = select_box(
            theme,
            self.tor.open.as_deref(),
            "st-bi-proxy",
            BUILTIN_FIELD_W,
            &b.proxy.kind,
            vec![
                (BuiltinProxyKind::App, "Same as Seiton".into()),
                (BuiltinProxyKind::Socks5, "SOCKS5".into()),
                (BuiltinProxyKind::None, "None".into()),
            ],
            |this, v, _, cx| this.tor_set(cx, |s| s.clients.builtin.proxy.kind = v),
            cx,
        );
        let section = section
            .row(
                theme,
                "Download limit",
                "",
                self.field_with_unit(theme, &f.bi_down, Some(BUILTIN_FIELD_W), Some("MiB/s"))
                    .into_any_element(),
            )
            .found_by("speed bandwidth")
            .row(
                theme,
                "Upload limit",
                "",
                self.field_with_unit(theme, &f.bi_up, Some(BUILTIN_FIELD_W), Some("MiB/s"))
                    .into_any_element(),
            )
            .found_by("speed bandwidth")
            .row(
                theme,
                "Seeding ratio",
                "",
                self.field(theme, &f.bi_seed, Some(BUILTIN_FIELD_W))
                    .into_any_element(),
            )
            .found_by("ratio upload stop")
            .row(
                theme,
                "Stop seeding when watched",
                "",
                self.tor_toggle(
                    theme,
                    "st-bi-watched",
                    b.seed_until_watched,
                    |s, v| s.clients.builtin.seed_until_watched = v,
                    cx,
                ),
            )
            .row(theme, "Proxy", "", proxy)
            .found_by("socks5 network connection");
        if b.proxy.kind == BuiltinProxyKind::Socks5 {
            self.proxy_rows(section, theme, &f.bi_proxy)
        } else {
            section
        }
    }

    /// How others reach the built-in client.
    fn builtin_network_rows(
        &mut self,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        let port = self.tor.bi_port.clone();
        Section::new("")
            .row(
                theme,
                "Open a port on the router (UPnP)",
                "",
                div()
                    .id("st-bi-upnp-row")
                    .tooltip(text_tooltip(
                        "More peers, but others can connect to you from the internet.",
                    ))
                    .child(self.tor_toggle(
                        theme,
                        "st-bi-upnp",
                        s.clients.builtin.upnp,
                        |s, v| s.clients.builtin.upnp = v,
                        cx,
                    ))
                    .into_any_element(),
            )
            .row(
                theme,
                "Port",
                "",
                self.field(theme, &port, Some(110.0)).into_any_element(),
            )
    }

    /// Two fields side by side, such as a host and its port.
    fn field_pair(
        &self,
        theme: &Theme,
        first: &Entity<InputState>,
        second: &Entity<InputState>,
        second_width: f32,
    ) -> Div {
        div()
            .flex_1()
            .max_w(px(560.0))
            .flex()
            .flex_row()
            .items_start()
            .gap(px(layout::SPACE_SM))
            .child(self.field(theme, first, None))
            .child(self.field(theme, second, Some(second_width)))
    }

    /// Username, password and a way to forget the password.
    fn login_fields(
        &self,
        theme: &Theme,
        user: &Entity<InputState>,
        password: &Entity<InputState>,
        account: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Narrower than usual, so the button still fits in a 900 px window.
        let field = |input| self.field(theme, input, None).min_w(px(120.0));
        div()
            .flex_1()
            .flex()
            .flex_row()
            .items_start()
            .gap(px(layout::SPACE_SM))
            .child(field(user))
            .child(field(password))
            .child(
                btn_ghost(theme, "Clear password")
                    .id("st-clear-password")
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.clear_client_password(account, cx)),
                    ),
            )
            .into_any_element()
    }

    /// qBittorrent: address, login, executable and test.
    fn qbt_connection(
        &mut self,
        section: Section,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        let f = self.tor.clone();
        let section = section
            .row(
                theme,
                "Web UI address",
                "",
                self.field_pair(theme, &f.qbt_host, &f.qbt_port, 90.0)
                    .into_any_element(),
            )
            .found_by("qbittorrent host port")
            .stacked(
                theme,
                "Login",
                "",
                self.login_fields(theme, &f.qbt_user, &f.qbt_pass, QBT_SECRET, cx),
            )
            .found_by("qbittorrent username password")
            .stacked(
                theme,
                "Executable",
                &found_hint(&s.clients.qbittorrent.path, &f.qbt_found),
                self.path_field(theme, &f.qbt_path, cx).into_any_element(),
            )
            .found_by("qbittorrent path");
        self.start_client_row(section, theme, s, cx)
            .row(
                theme,
                "Test connection",
                f.qbt_test.as_deref().unwrap_or(""),
                div()
                    .flex()
                    .flex_row()
                    .gap(px(layout::SPACE_SM))
                    .child(
                        btn_ghost(theme, "Check setup\u{2026}")
                            .id("st-qbt-setup")
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(super::SettingsEvent::OpenSetupHelper(
                                    crate::setup_helper::Tool::QBittorrent,
                                ));
                            })),
                    )
                    .child(
                        btn_ghost(theme, "Test")
                            .id("st-qbt-test")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.test_client(ClientKind::QBittorrent, window, cx)
                            })),
                    )
                    .into_any_element(),
            )
            .found_by("qbittorrent check setup install")
    }

    /// What qBittorrent does with a torrent it gets.
    fn qbt_rows(&mut self, theme: &Theme, s: &TorrentSettings, cx: &mut Context<Self>) -> Section {
        let qbt = &s.clients.qbittorrent;
        Section::new("")
            .row(
                theme,
                "Category",
                "",
                self.field(theme, &self.tor.qbt_category, None)
                    .into_any_element(),
            )
            .row(
                theme,
                "Tags",
                "",
                self.chips(theme, s, ChipList::QbtTags, cx),
            )
            .row(
                theme,
                "Add paused",
                "",
                self.tor_toggle(
                    theme,
                    "st-qbt-paused",
                    qbt.add_paused,
                    |s, v| s.clients.qbittorrent.add_paused = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Automatic torrent management",
                "",
                self.tor_toggle(
                    theme,
                    "st-qbt-tmm",
                    qbt.auto_tmm,
                    |s, v| s.clients.qbittorrent.auto_tmm = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Sequential download",
                "",
                self.tor_toggle(
                    theme,
                    "st-qbt-seq",
                    qbt.sequential,
                    |s, v| s.clients.qbittorrent.sequential = v,
                    cx,
                ),
            )
    }

    /// Transmission: address, HTTPS, login, executable and test.
    fn transmission_connection(
        &mut self,
        section: Section,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        let f = self.tor.clone();
        let tr = &s.clients.transmission;
        let section = section
            .row(
                theme,
                "RPC address",
                "",
                self.field_pair(theme, &f.tr_host, &f.tr_port, 90.0)
                    .into_any_element(),
            )
            .found_by("transmission host port")
            .row(
                theme,
                "Use HTTPS",
                "",
                self.tor_toggle(
                    theme,
                    "st-tr-tls",
                    tr.tls,
                    |s, v| s.clients.transmission.tls = v,
                    cx,
                ),
            )
            .stacked(
                theme,
                "Login",
                "",
                self.login_fields(theme, &f.tr_user, &f.tr_pass, TRANSMISSION_SECRET, cx),
            )
            .found_by("transmission username password")
            .stacked(
                theme,
                "Executable",
                &found_hint(&tr.path, &f.tr_found),
                self.path_field(theme, &f.tr_path, cx).into_any_element(),
            )
            .found_by("transmission path");
        self.start_client_row(section, theme, s, cx)
            .row(
                theme,
                "Test connection",
                f.tr_test.as_deref().unwrap_or(""),
                btn_ghost(theme, "Test")
                    .id("st-tr-test")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.test_client(ClientKind::Transmission, window, cx)
                    }))
                    .into_any_element(),
            )
            .found_by("transmission")
    }

    /// The application that opens torrents, and what it gets (11.5).
    fn external_rows(
        &mut self,
        section: Section,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        let mode_sel = select_box(
            theme,
            self.tor.open.as_deref(),
            "st-ext-mode",
            260.0,
            &s.download.external.mode,
            vec![
                (ExternalMode::Default, "System default".into()),
                (ExternalMode::Custom, "Custom application".into()),
            ],
            |this, v, _, cx| this.tor_set(cx, |s| s.download.external.mode = v),
            cx,
        );
        let custom = s.download.external.mode == ExternalMode::Custom;
        section
            .row(theme, "Application", "", mode_sel)
            .when(custom, |el| {
                el.stacked(
                    theme,
                    "Application path",
                    "",
                    self.path_field(theme, &self.tor.app_path, cx)
                        .into_any_element(),
                )
                .row(
                    theme,
                    "Extra arguments",
                    "",
                    self.field(theme, &self.tor.app_args, None)
                        .into_any_element(),
                )
            })
            .row(
                theme,
                "Open downloaded .torrent files",
                "",
                self.tor_toggle(
                    theme,
                    "st-ext-open",
                    s.download.external.open,
                    |s, v| s.download.external.open = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Use magnet links if available",
                "",
                self.tor_toggle(
                    theme,
                    "st-magnet",
                    s.download.use_magnet,
                    |s, v| s.download.use_magnet = v,
                    cx,
                ),
            )
    }
}

/// A folder in a select: a long path keeps its end, which is what tells two folders apart.
fn folder_label(folder: &Path) -> SharedString {
    const MAX: usize = 38;
    let full = folder.display().to_string();
    if full.chars().count() <= MAX {
        return full.into();
    }
    let sep = std::path::MAIN_SEPARATOR;
    let mut end = String::new();
    for part in folder.iter().rev().map(|p| p.to_string_lossy()) {
        if !end.is_empty() && end.chars().count() + part.chars().count() + 1 > MAX {
            break;
        }
        end = format!("{sep}{part}{end}");
    }
    format!("\u{2026}{end}").into()
}

/// The text of a number whose 0 is the field's placeholder.
fn unless_zero(n: u32) -> String {
    if n == 0 { String::new() } else { n.to_string() }
}

/// The choices for "Quality", with the saved one when it is none of them.
fn quality_choices(saved: &str) -> Vec<(String, SharedString)> {
    let mut all = vec![(String::new(), "Up to 1080p".into())];
    let usual = ["2160p", "1080p", "720p", "480p"];
    let other = (!saved.is_empty() && !usual.contains(&saved)).then_some(saved);
    let some = usual.into_iter().chain(other);
    all.extend(some.map(|q| (q.to_owned(), SharedString::from(q.to_owned()))));
    all
}

const MAX_LIMIT_MIB: f64 = 1000.0;
const MAX_SEED_RATIO: f64 = 1000.0;

/// Format a non-negative number with at most two decimal places, dropping trailing zeroes.
fn format_decimal(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Parse a non-negative decimal with `.` or `,` (rejects signs, exponents, NaN/inf).
fn parse_decimal(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut sep = false;
    let mut digit = false;
    for b in text.bytes() {
        match b {
            b'0'..=b'9' => digit = true,
            b'.' | b',' if !sep => sep = true,
            _ => return None,
        }
    }
    if !digit {
        return None;
    }
    let v: f64 = text.replace(',', ".").parse().ok()?;
    v.is_finite().then_some(v)
}

/// Stored KiB/s (0 = no limit) as short MiB/s text for the built-in limit fields.
fn format_limit_mib(kib: u32) -> String {
    if kib == 0 {
        String::new()
    } else {
        format_decimal(f64::from(kib) / 1024.0)
    }
}

/// MiB/s text (empty or 0 = no limit) to stored KiB/s, enforcing `MIN_LIMIT_KIB`.
fn parse_limit_mib(text: &str) -> Result<u32, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(0);
    }
    let Some(mib) = parse_decimal(text) else {
        return Err("Enter a number in MiB/s.".into());
    };
    if mib == 0.0 {
        return Ok(0);
    }
    if mib > MAX_LIMIT_MIB {
        return Err(format!("At most {} MiB/s.", format_decimal(MAX_LIMIT_MIB)));
    }
    let kib = (mib * 1024.0).round() as u32;
    if kib < BuiltinSettings::MIN_LIMIT_KIB {
        let min_mib = (f64::from(BuiltinSettings::MIN_LIMIT_KIB) / 1024.0 * 100.0).ceil() / 100.0;
        return Err(format!("At least {} MiB/s.", format_decimal(min_mib)));
    }
    Ok(kib)
}

/// Stored `seed_ratio_percent` (`None` = no limit, `Some(0)` = no seeding) as ratio text.
fn format_seed_ratio(percent: Option<u32>) -> String {
    match percent {
        None => String::new(),
        Some(p) => format_decimal(f64::from(p) / 100.0),
    }
}

/// Ratio text (empty = no limit, 0 = no seeding) to stored `seed_ratio_percent`.
fn parse_seed_ratio(text: &str) -> Result<Option<u32>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let Some(ratio) = parse_decimal(text) else {
        return Err("Enter 0 or more.".into());
    };
    if ratio > MAX_SEED_RATIO {
        return Err(format!("At most {}.", format_decimal(MAX_SEED_RATIO)));
    }
    let pct = (ratio * 100.0).round() as u32;
    if ratio > 0.0 && pct == 0 {
        return Err("At least 0.01.".into());
    }
    Ok(Some(pct))
}

/// #285, TOR-13: with no path typed, the executable found on this computer is used.
fn found_hint(typed: &str, found: &Option<String>) -> String {
    match found {
        _ if !typed.trim().is_empty() => String::new(),
        Some(p) => format!("Auto-detected: {p}"),
        None => "Not found".into(),
    }
}

impl crate::pages::torrents::SelectHost for SettingsView {
    fn select_open(&mut self) -> &mut Option<String> {
        &mut self.tor.open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_choices_keep_a_saved_value() {
        let labels = |saved| -> Vec<String> {
            let choices = quality_choices(saved).into_iter();
            choices.map(|(_, l)| l.to_string()).collect()
        };
        let usual = ["Up to 1080p", "2160p", "1080p", "720p", "480p"];
        assert_eq!(labels(""), usual);
        assert_eq!(labels("720p"), usual);
        assert_eq!(labels("540p")[5], "540p");
    }

    #[test]
    fn chips_edit_their_own_list() {
        let mut s = TorrentSettings::default();
        for (list, words) in [
            (ChipList::Groups, "SubsPlease,Erai-raws"),
            (ChipList::Never, "HEVC"),
            (ChipList::QbtTags, "anime"),
        ] {
            list.set(&mut s, words.into());
            assert_eq!(list.of(&s), words);
        }
        assert_eq!(s.automatic.wishes.groups, ["SubsPlease", "Erai-raws"]);
        assert_eq!(s.automatic.wishes.never, ["HEVC"]);
        assert_eq!(s.clients.qbittorrent.tags, "anime");
    }

    #[test]
    fn long_folders_keep_their_end() {
        let label = |parts: &[&str]| {
            let path: std::path::PathBuf = parts.iter().collect();
            folder_label(&path).replace('\\', "/")
        };
        assert_eq!(label(&["media", "Anime"]), "media/Anime");
        let deep = ["a-long-folder-name", "another-long-name", "disk", "Anime"];
        assert_eq!(label(&deep), "\u{2026}/another-long-name/disk/Anime");
        let one = "x".repeat(60);
        assert_eq!(label(&["media", &one]), format!("\u{2026}/{one}"));
    }

    #[test]
    fn speed_limit_conversions_round_trip_and_validate() {
        assert_eq!(format_limit_mib(0), "");
        assert_eq!(format_limit_mib(512), "0.5");
        assert_eq!(format_limit_mib(1024), "1");
        assert_eq!(format_limit_mib(1500), "1.46");
        assert_eq!(format_limit_mib(5 * 1024), "5");
        assert_eq!(format_limit_mib(BuiltinSettings::MIN_LIMIT_KIB), "0.02");

        assert_eq!(parse_limit_mib(""), Ok(0));
        assert_eq!(parse_limit_mib("   "), Ok(0));
        assert_eq!(parse_limit_mib("0"), Ok(0));
        assert_eq!(parse_limit_mib("0.0"), Ok(0));
        assert_eq!(parse_limit_mib("0,0"), Ok(0));
        assert_eq!(parse_limit_mib("0.5"), Ok(512));
        assert_eq!(parse_limit_mib("2,5"), Ok(2560));
        assert_eq!(parse_limit_mib("5"), Ok(5120));
        assert_eq!(parse_limit_mib("1.46"), Ok(1495));
        assert_eq!(parse_limit_mib("0.02"), Ok(20));
        assert_eq!(parse_limit_mib("0.016"), Ok(16));

        let too_low = parse_limit_mib("0.01").unwrap_err();
        assert_eq!(too_low, "At least 0.02 MiB/s.");
        assert!(parse_limit_mib("0.015").is_err());
        assert!(parse_limit_mib("-1").is_err());
        assert!(parse_limit_mib("abc").is_err());
        assert!(parse_limit_mib("1.2.3").is_err());
        assert!(parse_limit_mib("1001").is_err());
    }

    #[test]
    fn seed_ratio_conversions_round_trip_and_validate() {
        assert_eq!(format_seed_ratio(None), "");
        assert_eq!(format_seed_ratio(Some(0)), "0");
        assert_eq!(format_seed_ratio(Some(100)), "1");
        assert_eq!(format_seed_ratio(Some(150)), "1.5");
        assert_eq!(format_seed_ratio(Some(125)), "1.25");
        assert_eq!(format_seed_ratio(Some(200)), "2");

        assert_eq!(parse_seed_ratio(""), Ok(None));
        assert_eq!(parse_seed_ratio("  "), Ok(None));
        assert_eq!(parse_seed_ratio("0"), Ok(Some(0)));
        assert_eq!(parse_seed_ratio("0.0"), Ok(Some(0)));
        assert_eq!(parse_seed_ratio("0,0"), Ok(Some(0)));
        assert_eq!(parse_seed_ratio("1"), Ok(Some(100)));
        assert_eq!(parse_seed_ratio("1.5"), Ok(Some(150)));
        assert_eq!(parse_seed_ratio("1,5"), Ok(Some(150)));
        assert_eq!(parse_seed_ratio("2"), Ok(Some(200)));
        assert_eq!(parse_seed_ratio("1.256"), Ok(Some(126)));

        assert!(parse_seed_ratio("0.004").is_err());
        assert!(parse_seed_ratio("-1").is_err());
        assert!(parse_seed_ratio("abc").is_err());
        assert!(parse_seed_ratio("1001").is_err());
    }
}
