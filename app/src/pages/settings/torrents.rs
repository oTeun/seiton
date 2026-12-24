//! Settings > Torrents (SET-TOR-01..03, SET-ADV-02 torrent part, DATA-07 torrent part), one
//! tab each: discovery (11.1), downloads (11.2) with the advanced values (11.5), clients with
//! keyring passwords and Test (11.4) and filters (11.3, `torrents/filters.rs`). The torrent
//! caches (11.6) are shown under Network & Storage. Everything saves as it changes; text fields
//! when Enter is pressed or they lose focus (#36).

use gpui::{
    AnyElement, Context, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_core::stats::format_bytes;
use seiton_torrent::TorrentSettings;
use seiton_torrent::model::FeedSource;
use seiton_torrent::settings::{
    BuiltinSettings, ClientKind, ExternalMode, QueueStart, SortBy, SortOrder,
};
use seiton_ui::button::btn_ghost;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::{Theme, ink, layout};
use seiton_ui::toggle::toggle_switch;
use seiton_ui::typography::ui_size;

use super::SettingsView;
use super::kit::Section;
use super::{TorrentTab, bind, validate};
use crate::pages::text_field;
use crate::pages::torrents::{caption, read_input, select_box, set_input};
use crate::torrent_service::{QBT_SECRET, TRANSMISSION_SECRET};

/// Horizontal padding of settings rows (matches `settings::kit::ROW_PAD_X`, #348).
const SETTINGS_ROW_PAD_X: f32 = 20.0;

#[derive(Clone)]
pub struct TorSettingsForm {
    interval: Entity<InputState>,
    custom_name: Entity<InputState>,
    custom_url: Entity<InputState>,
    search_override: Entity<InputState>,
    fallback_folder: Entity<InputState>,
    app_path: Entity<InputState>,
    app_args: Entity<InputState>,
    archive_limit: Entity<InputState>,
    torrent_dir: Entity<InputState>,
    subfolder_template: Entity<InputState>,
    qbt_host: Entity<InputState>,
    qbt_port: Entity<InputState>,
    qbt_user: Entity<InputState>,
    qbt_pass: Entity<InputState>,
    qbt_category: Entity<InputState>,
    /// A tag to add to the qBittorrent tags (shown as chips).
    qbt_tag_new: Entity<InputState>,
    qbt_path: Entity<InputState>,
    tr_host: Entity<InputState>,
    tr_port: Entity<InputState>,
    tr_user: Entity<InputState>,
    tr_pass: Entity<InputState>,
    tr_path: Entity<InputState>,
    /// The built-in client's numbers; empty is 0, "automatic" or "no limit".
    bi_port: Entity<InputState>,
    bi_down: Entity<InputState>,
    bi_up: Entity<InputState>,
    bi_peers: Entity<InputState>,
    feed_test: Option<String>,
    qbt_test: Option<String>,
    tr_test: Option<String>,
    message: Option<String>,
    cache: Option<seiton_torrent::service::CacheStats>,
    /// The client executables found on this computer (#285, TOR-13), looked up when the page
    /// opens, shown when no path is typed.
    qbt_found: Option<String>,
    tr_found: Option<String>,
    /// Open select popover (key), as in `select_box`.
    pub open: Option<String>,
}

fn masked(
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
    }

    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let f = Self {
            interval: text_field(window, cx, "60"),
            custom_name: text_field(window, cx, "Name"),
            custom_url: text_field(window, cx, "https://example.org/rss"),
            search_override: text_field(window, cx, "https://example.org/?q=%title%"),
            fallback_folder: text_field(window, cx, "Optional"),
            app_path: text_field(window, cx, "Path to executable"),
            app_args: text_field(window, cx, ""),
            archive_limit: text_field(window, cx, "1000"),
            torrent_dir: text_field(window, cx, ""),
            subfolder_template: text_field(window, cx, "%romaji%"),
            qbt_host: text_field(window, cx, "127.0.0.1"),
            qbt_port: text_field(window, cx, "8080"),
            qbt_user: text_field(window, cx, "Username"),
            qbt_pass: masked(window, cx, "Password"),
            qbt_category: text_field(window, cx, "Category"),
            qbt_tag_new: text_field(window, cx, "Add a tag"),
            qbt_path: text_field(window, cx, "Auto-detected"),
            tr_host: text_field(window, cx, "127.0.0.1"),
            tr_port: text_field(window, cx, "9091"),
            tr_user: text_field(window, cx, "Username"),
            tr_pass: masked(window, cx, "Password"),
            tr_path: text_field(window, cx, "Auto-detected"),
            bi_port: text_field(window, cx, "Automatic"),
            bi_down: text_field(window, cx, "No limit"),
            bi_up: text_field(window, cx, "No limit"),
            bi_peers: text_field(window, cx, "100"),
            feed_test: None,
            qbt_test: None,
            tr_test: None,
            message: None,
            cache: None,
            qbt_found: None,
            tr_found: None,
            open: None,
        };
        f.bind_all(window, cx);
        f
    }

    /// Every field saves itself (#36).
    fn bind_all(&self, window: &mut Window, cx: &mut Context<SettingsView>) {
        bind(
            window,
            cx,
            "Check interval",
            &self.interval,
            |t: &str| validate::number(t, 10, 3600),
            |this, v, _, cx| this.tor_set(cx, |s| s.discovery.check_interval_min = v),
        );
        bind(
            window,
            cx,
            "Custom search URL",
            &self.search_override,
            validate::search_url,
            |this, v, _, cx| this.tor_set(cx, |s| s.discovery.search_url_override = v),
        );
        bind(
            window,
            cx,
            "Fallback download folder",
            &self.fallback_folder,
            validate::optional_folder,
            |this, v, _, cx| this.tor_set(cx, |s| s.download.fallback_folder = v),
        );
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
            "History limit",
            &self.archive_limit,
            |t: &str| validate::number(t, 0, 1_000_000),
            |this, v, _, cx| this.tor_set(cx, |s| s.filter.archive_limit = v),
        );
        bind(
            window,
            cx,
            ".torrent files folder",
            &self.torrent_dir,
            validate::optional_folder,
            |this, v, _, cx| this.tor_set(cx, |s| s.download.torrent_file_dir = v),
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
            &self.qbt_tag_new,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.add_qbt_tags(window, cx);
                }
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
        let limit = |t: &str| {
            if t.trim() == "0" {
                return Ok(0);
            }
            validate::optional_number(t, BuiltinSettings::MIN_LIMIT_KIB, 1_000_000)
                .map(Option::unwrap_or_default)
        };
        bind(
            window,
            cx,
            "Download limit",
            &self.bi_down,
            limit,
            |this, v, _, cx| this.tor_set(cx, |s| s.clients.builtin.down_limit_kib = v),
        );
        bind(
            window,
            cx,
            "Upload limit",
            &self.bi_up,
            limit,
            |this, v, _, cx| this.tor_set(cx, |s| s.clients.builtin.up_limit_kib = v),
        );
        bind(
            window,
            cx,
            "Peers per torrent",
            &self.bi_peers,
            |t: &str| validate::number(t, 1, 1000),
            |this, v, _, cx| this.tor_set(cx, |s| s.clients.builtin.max_peers = v),
        );
    }
}

impl SettingsView {
    /// Load the torrent settings into the fields (Settings page opened).
    pub(crate) fn sync_torrent_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |st, _| {
            st.refresh_torrent_settings();
            st.torrent.filters = st.services.torrents.filters();
        });
        let (s, stats, qbt_found, tr_found) = self.state.update(cx, |st, _| {
            let svc = &st.services.torrents;
            let found = |kind| {
                svc.found_client(kind)
                    .map(|p| p.to_string_lossy().into_owned())
            };
            (
                st.torrent.settings.clone(),
                svc.cache_stats(),
                found(ClientKind::QBittorrent),
                found(ClientKind::Transmission),
            )
        });
        self.tor.qbt_found = qbt_found;
        self.tor.tr_found = tr_found;
        let f = &self.tor;
        let pairs = [
            (&f.interval, s.discovery.check_interval_min.to_string()),
            (&f.search_override, s.discovery.search_url_override.clone()),
            (&f.fallback_folder, s.download.fallback_folder.clone()),
            (&f.app_path, s.download.external.path.clone()),
            (&f.app_args, s.download.external.extra_args.clone()),
            (&f.archive_limit, s.filter.archive_limit.to_string()),
            (&f.torrent_dir, s.download.torrent_file_dir.clone()),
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
            (&f.bi_down, unless_zero(s.clients.builtin.down_limit_kib)),
            (&f.bi_up, unless_zero(s.clients.builtin.up_limit_kib)),
            (&f.bi_peers, s.clients.builtin.max_peers.to_string()),
        ];
        let pairs: Vec<_> = pairs.into_iter().map(|(e, v)| (e.clone(), v)).collect();
        for (e, v) in pairs {
            set_input(&e, v, window, cx);
        }
        self.tor.cache = Some(stats);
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

    /// Add the typed tag(s) to qBittorrent's tags.
    fn add_qbt_tags(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.tor.qbt_tag_new.clone();
        let typed = read_input(&input, cx);
        if typed.is_empty() {
            return;
        }
        self.tor_set(cx, |s| {
            let q = &mut s.clients.qbittorrent;
            q.tags = validate::add_tags(&q.tags, &typed);
        });
        set_input(&input, "", window, cx);
    }

    /// qBittorrent's tags as removable chips, then a field to add more.
    fn qbt_tag_editor(&self, theme: &Theme, tags: &str, cx: &mut Context<Self>) -> AnyElement {
        let chips = validate::split_tags(tags)
            .into_iter()
            .enumerate()
            .map(|(i, tag)| {
                let name = tag.clone();
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .pl(px(8.0))
                    .pr(px(2.0))
                    .py(px(2.0))
                    .rounded(px(layout::CONTROL_RADIUS))
                    .bg(ink(0.06))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .child(tag)
                    .child(
                        div()
                            .id(ElementId::NamedInteger("st-qbt-tag-rm".into(), i as u64))
                            .p(px(2.0))
                            .rounded(px(layout::RADIUS_SM))
                            .cursor_pointer()
                            .hover(|s| s.bg(ink(0.10)))
                            .child(
                                icon(Icon::Close)
                                    .size(px(12.0))
                                    .text_color(theme.text_muted),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tor_set(cx, |s| {
                                    let q = &mut s.clients.qbittorrent;
                                    q.tags = validate::remove_tag(&q.tags, &name);
                                })
                            })),
                    )
            });
        div()
            .flex_1()
            .max_w(px(560.0))
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .children(chips)
            .child(self.field(theme, &self.tor.qbt_tag_new, Some(160.0)))
            .child(
                btn_ghost(theme, "Add")
                    .id("st-qbt-tag-add")
                    .on_click(cx.listener(|this, _, window, cx| this.add_qbt_tags(window, cx))),
            )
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
        self.state
            .read(cx)
            .services
            .torrents
            .set_client_secrets(crate::torrent_service::load_secrets());
        let f = &self.tor;
        let input = if account == QBT_SECRET {
            f.qbt_pass.clone()
        } else {
            f.tr_pass.clone()
        };
        set_input(&input, "", window, cx);
        self.tor_message(msg, cx);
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
        self.tor_message("Feed added.", cx);
    }

    fn test_current_feed(&mut self, cx: &mut Context<Self>) {
        let (svc, url) = {
            let t = &self.state.read(cx).torrent;
            let url = t
                .sources
                .iter()
                .find(|s| s.id == t.settings.discovery.source_id)
                .map(|s| s.latest_url.clone())
                .unwrap_or_default();
            (self.state.read(cx).services.torrents.clone(), url)
        };
        if url.is_empty() {
            return;
        }
        self.tor.feed_test = Some("Testing\u{2026}".into());
        let task = gpui_tokio::Tokio::spawn(cx, async move { svc.test_feed(&url).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.tor.feed_test = Some(match r {
                    Ok(Ok(t)) => {
                        let word = if t.item_count == 1 { "item" } else { "items" };
                        match t.first_title {
                            Some(first) if !first.is_empty() => format!(
                                "{} {word} ({}), first: {first}",
                                t.item_count,
                                t.kind.label(),
                            ),
                            _ => format!("{} {word} ({})", t.item_count, t.kind.label()),
                        }
                    }
                    Ok(Err(e)) => e,
                    Err(e) => e.to_string(),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn clear_client_password(&mut self, account: &'static str, cx: &mut Context<Self>) {
        let msg = match seiton_platform::secrets::save_secret(account, "") {
            Ok(()) => "Password removed from the keyring.".to_string(),
            Err(e) => format!("Could not remove the password: {e}"),
        };
        self.state
            .read(cx)
            .services
            .torrents
            .set_client_secrets(crate::torrent_service::load_secrets());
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

    /// The torrent caches (11.6), shown under Settings > Network & Storage.
    pub(super) fn settings_torrent_caches(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Section {
        let cache = self.tor.cache.clone();
        // ---- cache (11.6) ----
        let stats = cache.unwrap_or_default();
        let clear = |key: &'static str, what: u8, cx: &mut Context<Self>| {
            btn_ghost(theme, "Clear")
                .id(key)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let svc = this.state.read(cx).services.torrents.clone();
                    match what {
                        0 => svc.clear_torrent_files(),
                        1 => svc.archive_clear(),
                        2 => svc.clear_feed_cache(false),
                        _ => svc.clear_feed_cache(true),
                    }
                    this.tor.cache = Some(svc.cache_stats());
                    cx.notify();
                }))
                .into_any_element()
        };
        let items_label = |n: usize| {
            let word = if n == 1 { "item" } else { "items" };
            format!("{n} {word}")
        };
        Section::new("Torrent caches")
            .keywords("clear")
            .row(
                theme,
                ".torrent files",
                &format!(
                    "{} \u{b7} {}",
                    items_label(stats.torrent_files.0),
                    format_bytes(stats.torrent_files.1)
                ),
                clear("st-clear-files", 0, cx),
            )
            .row(
                theme,
                "History",
                &items_label(stats.history),
                clear("st-clear-history", 1, cx),
            )
            .row(
                theme,
                "Feed",
                &format!(
                    "{} \u{b7} {} \u{b7} Used while offline.",
                    items_label(stats.feed_cache.0),
                    format_bytes(stats.feed_cache.1)
                ),
                clear("st-clear-feeds", 2, cx),
            )
            .row(
                theme,
                "Search",
                &format!(
                    "{} \u{b7} {}",
                    items_label(stats.search_cache.0),
                    format_bytes(stats.search_cache.1)
                ),
                clear("st-clear-search", 3, cx),
            )
    }

    /// Settings > Torrents > Automatic downloads: the filters in plain sentences and where the
    /// files go, each with a way to change them (8.11.4).
    fn what_gets_downloaded(
        &mut self,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        use seiton_torrent::automatic::filter_sentence;
        use seiton_torrent::filter::FilterAction;
        let (filters, lookup, has_library) = self.state.update(cx, |st, _| {
            (
                st.torrent.filters.clone(),
                st.torrent_lookup().unwrap_or_default(),
                !st.settings.library.folders.is_empty(),
            )
        });
        let enabled: Vec<_> = filters.iter().filter(|f| f.enabled).collect();
        let line = |f: &seiton_torrent::filter::Filter| {
            div()
                .flex()
                .flex_row()
                .items_start()
                .gap(px(10.0))
                .px(px(SETTINGS_ROW_PAD_X))
                .py(px(5.0))
                .child(
                    div()
                        .w(px(64.0))
                        .flex_none()
                        .flex()
                        .child(crate::pages::torrents::action_pill(theme, f.action)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(ui_size(layout::TEXT_BODY))
                                .child(SharedString::from(f.name.clone())),
                        )
                        .child(caption(theme, filter_sentence(f, lookup.as_ref()))),
                )
        };
        let mut section = Section::new("What gets downloaded")
            .keywords("filters select prefer rank skip discard folder client where")
            .when(!s.filter.enabled, |sec| {
                sec.description("Filters are off, so nothing is selected or downloaded.")
            });
        for action in [
            FilterAction::Select,
            FilterAction::Prefer,
            FilterAction::Rank,
            FilterAction::Discard,
        ] {
            for f in enabled.iter().filter(|f| f.action == action) {
                section = section.child(line(f));
            }
        }
        if enabled.is_empty() {
            section = section.child(
                div()
                    .px(px(SETTINGS_ROW_PAD_X))
                    .py(px(layout::SPACE_SM))
                    .child(caption(
                        theme,
                        "No filters are enabled, so nothing is selected.",
                    )),
            );
        }
        let client = s.download.client;
        let custom = !s.download.fallback_folder.trim().is_empty();
        // Mirrors seiton_torrent::download::download_path.
        let folder = match (s.download.use_anime_folder, custom, has_library) {
            (false, _, _) => "the client's default folder",
            (true, true, _) => "the anime's folder, or your download folder",
            (true, false, true) => "the anime's folder, or a new folder in your library",
            (true, false, false) => "the anime's folder, or the client's default folder",
        };
        let tab_button = |label: &'static str, id: &'static str, tab: TorrentTab| {
            btn_ghost(theme, label)
                .id(id)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.commit_settings_fields(window, cx);
                    this.form.torrent_tab = tab;
                    this.tor.clear_transient();
                    cx.notify();
                }))
                .into_any_element()
        };
        section
            .row(
                theme,
                "Filters",
                "",
                tab_button("Edit filters", "st-auto-edit-filters", TorrentTab::Filters),
            )
            .row(
                theme,
                "Where files go",
                &format!("{}, into {folder}.", client.label()),
                tab_button("Change", "st-auto-where", TorrentTab::Downloads),
            )
    }

    /// Settings > Torrents, each section with its tab.
    pub(super) fn settings_torrents(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<(TorrentTab, Section)> {
        let (s, sources) = {
            let t = &self.state.read(cx).torrent;
            (t.settings.clone(), t.sources.clone())
        };
        let message = self.tor.message.clone();
        let automatic = self.tor_automatic_section(theme, &s, cx);
        let wanted = self.what_gets_downloaded(theme, &s, cx);
        let discovery = self.tor_feeds_section(theme, &s, &sources, message.clone(), cx);
        let downloads = self.tor_downloads_section(theme, &s, message.clone(), cx);
        let clients = self.tor_clients_sections(theme, &s, message, cx);
        let filters = Section::new("Filters")
            .keywords("filter prefer discard")
            .bare()
            .child(
                self.torrents
                    .update(cx, |t, cx| t.torrent_filters_section(theme, cx)),
            );
        let mut out = vec![
            (TorrentTab::Automatic, automatic),
            (TorrentTab::Automatic, wanted),
            (TorrentTab::Discovery, discovery),
            (TorrentTab::Downloads, downloads),
        ];
        out.extend(clients.into_iter().map(|s| (TorrentTab::Clients, s)));
        out.push((TorrentTab::Filters, filters));
        out
    }

    /// Automatic downloads (8.11, #165): the switch, waiting for a better release, group
    /// searches, background checks and notifications.
    fn tor_automatic_section(
        &mut self,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        let open = self.tor.open.clone();
        // 8.11.2: "Wait for a better release" choices, in minutes (0 = don't wait).
        let wait_options: Vec<(u32, SharedString)> = [0, 15, 30, 60, 120, 360]
            .into_iter()
            .chain(
                (![0, 15, 30, 60, 120, 360].contains(&s.automatic.wait_minutes))
                    .then_some(s.automatic.wait_minutes),
            )
            .map(|m| {
                let label = match m {
                    0 => "Don't wait".to_string(),
                    m if m % 60 == 0 => {
                        format!("{} hour{}", m / 60, if m == 60 { "" } else { "s" })
                    }
                    m => format!("{m} minutes"),
                };
                (m, label.into())
            })
            .collect();
        let wait = select_box(
            theme,
            open.as_deref(),
            "st-auto-wait",
            160.0,
            &s.automatic.wait_minutes,
            wait_options,
            |this, v, _, cx| this.tor_set(cx, |s| s.automatic.wait_minutes = v),
            cx,
        );
        let on = s.automatic.enabled;
        Section::new("Automatic downloads")
            .keywords("automatic download check interval background wait better release group search notify")
            .row(
                theme,
                "Download new episodes automatically",
                "",
                self.tor_toggle(
                    theme,
                    "st-automatic",
                    on,
                    |s, v| s.automatic.enabled = v,
                    cx,
                ),
            )
            .sub(
                theme,
                "Wait for a better release",
                "",
                wait,
                on,
            )
            .sub(
                theme,
                "Also search for groups your filters name",
                "",
                self.tor_toggle(
                    theme,
                    "st-group-searches",
                    s.automatic.group_searches,
                    |s, v| s.automatic.group_searches = v,
                    cx,
                ),
                on,
            )
            .row(
                theme,
                "Check for new torrents in the background",
                "",
                self.tor_toggle(
                    theme,
                    "st-auto",
                    s.discovery.auto_check,
                    |s, v| s.discovery.auto_check = v,
                    cx,
                ),
            )
            .sub(
                theme,
                "Check interval (minutes)",
                "",
                self.field(theme, &self.tor.interval, Some(100.0))
                    .into_any_element(),
                s.discovery.auto_check,
            )
            .row(
                theme,
                "Download notifications",
                "Requires General \u{203a} Notifications \u{203a} Torrents.",
                self.tor_toggle(
                    theme,
                    "st-auto-notify",
                    s.automatic.notify,
                    |s, v| s.automatic.notify = v,
                    cx,
                ),
            )
    }

    /// Feeds (11.1): the feeds for new releases and for searching, and custom feeds.
    fn tor_feeds_section(
        &mut self,
        theme: &Theme,
        s: &TorrentSettings,
        sources: &[FeedSource],
        message: Option<String>,
        cx: &mut Context<Self>,
    ) -> Section {
        let open = self.tor.open.clone();
        let feed_test = self.tor.feed_test.clone();
        let source_opts: Vec<(String, SharedString)> = sources
            .iter()
            .map(|s| (s.id.clone(), s.name.clone().into()))
            .collect();
        let search_opts: Vec<(String, SharedString)> = sources
            .iter()
            .filter(|s| s.search_url.is_some() || s.id == "subsplease")
            .map(|s| (s.id.clone(), s.name.clone().into()))
            .collect();
        let source_sel = select_box(
            theme,
            open.as_deref(),
            "st-source",
            220.0,
            &s.discovery.source_id,
            source_opts,
            |this, v, _, cx| this.tor_set(cx, |s| s.discovery.source_id = v),
            cx,
        );
        let search_sel = select_box(
            theme,
            open.as_deref(),
            "st-search-source",
            220.0,
            &s.discovery.search_source_id,
            search_opts,
            |this, v, _, cx| this.tor_set(cx, |s| s.discovery.search_source_id = v),
            cx,
        );
        let custom_sources: Vec<FeedSource> =
            sources.iter().filter(|s| !s.builtin).cloned().collect();
        let mut discovery = Section::new("Feeds")
            .keywords("rss nyaa source search")
            .when_some(message.clone(), |s, m| s.notice(caption(theme, m)))
            .notice(caption(
                theme,
                "Feeds are third-party sites not hosted or verified by Seiton.",
            ))
            .row(
                theme,
                "New releases feed",
                "",
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(source_sel)
                    .child(
                        btn_ghost(theme, "Test")
                            .id("st-test-feed")
                            .on_click(cx.listener(|this, _, _, cx| this.test_current_feed(cx))),
                    )
                    .into_any_element(),
            )
            .children(feed_test.map(|t| {
                div()
                    .px(px(SETTINGS_ROW_PAD_X))
                    .py(px(6.0))
                    .child(caption(theme, t))
            }))
            .row(theme, "Search feed", "", search_sel)
            .row(
                theme,
                "Custom search URL",
                "Overrides the search feed. Use %title% for the query.",
                self.field(theme, &self.tor.search_override, None)
                    .into_any_element(),
            );
        for src in custom_sources {
            let id = src.id.clone();
            discovery = discovery.row(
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
        discovery = discovery.row(
            theme,
            "Add custom feed",
            "RSS URL; include %title% to enable search.",
            div()
                .flex_1()
                .max_w(px(560.0))
                .flex()
                .flex_row()
                .items_start()
                .gap(px(6.0))
                .child(self.field(theme, &self.tor.custom_name, Some(140.0)))
                .child(self.field(theme, &self.tor.custom_url, None))
                .child(btn_ghost(theme, "Add").id("st-add-feed").on_click(
                    cx.listener(|this, _, window, cx| this.add_custom_source(window, cx)),
                ))
                .into_any_element(),
        );
        discovery
    }

    /// Downloads (11.2, SET-TOR-02): the queue, folders, the client and its options.
    fn tor_downloads_section(
        &mut self,
        theme: &Theme,
        s: &TorrentSettings,
        message: Option<String>,
        cx: &mut Context<Self>,
    ) -> Section {
        let downloads = Section::new("Downloads")
            .keywords("folder magnet queue start hold")
            .when_some(message, |s, m| s.notice(caption(theme, m)));
        let downloads = self.download_queue_rows(downloads, theme, s, cx);
        let downloads = self.download_folder_rows(downloads, theme, s, cx);
        self.download_advanced_rows(downloads, theme, s, cx)
    }

    /// When downloads start and in which order.
    fn download_queue_rows(
        &mut self,
        section: Section,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        let open = self.tor.open.clone();
        let sort_sel = select_box(
            theme,
            open.as_deref(),
            "st-sort",
            200.0,
            &s.download.sort_by,
            vec![
                (SortBy::EpisodeNumber, "Episode number".into()),
                (SortBy::ReleaseDate, "Release date".into()),
            ],
            |this, v, _, cx| this.tor_set(cx, |s| s.download.sort_by = v),
            cx,
        );
        let order_sel = select_box(
            theme,
            open.as_deref(),
            "st-order",
            180.0,
            &s.download.sort_order,
            vec![
                (SortOrder::Ascending, "Ascending".into()),
                (SortOrder::Descending, "Descending".into()),
            ],
            |this, v, _, cx| this.tor_set(cx, |s| s.download.sort_order = v),
            cx,
        );
        // #285: one queue; it starts by itself or when Start is pressed.
        let queue_start_sel = select_box(
            theme,
            open.as_deref(),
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
        section
            .row(
                theme,
                "Start downloads",
                "Manual mode holds new downloads in Torrents \u{203a} Downloads.",
                queue_start_sel,
            )
            .row(
                theme,
                "Download queue order",
                "",
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(sort_sel)
                    .child(order_sel)
                    .into_any_element(),
            )
    }

    /// Where downloads go: the anime's folder, the fallback folder and its subfolders.
    fn download_folder_rows(
        &mut self,
        section: Section,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        let use_folder = s.download.use_anime_folder;
        let custom_folder = use_folder && !s.download.fallback_folder.trim().is_empty();
        let has_library = !self.state.read(cx).settings.library.folders.is_empty();
        let folder_input = self.tor.fallback_folder.clone();
        section
            .row(
                theme,
                "Download to anime folder",
                "When off, uses the client's default folder.",
                self.tor_toggle(
                    theme,
                    "st-anime-folder",
                    use_folder,
                    |s, v| s.download.use_anime_folder = v,
                    cx,
                ),
            )
            .when(use_folder, |el| {
                el.row(
                    theme,
                    "Fallback download folder",
                    if has_library {
                        "When an anime has no folder. Empty creates one in your first library \
                         folder."
                    } else {
                        "When an anime has no folder. Empty uses the client's default folder."
                    },
                    self.path_field(theme, &folder_input, true, cx)
                        .into_any_element(),
                )
            })
            .when(custom_folder, |el| {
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
    }

    /// Which client downloads, and for an external application how it is started.
    fn download_client_rows(
        &mut self,
        section: Section,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        let open = self.tor.open.clone();
        let client = s.download.client;
        let client_sel = select_box(
            theme,
            open.as_deref(),
            "st-client",
            260.0,
            &client,
            ClientKind::ALL
                .iter()
                .map(|k| (*k, SharedString::from(k.label())))
                .collect(),
            |this, v, _, cx| this.tor_set(cx, |s| s.download.client = v),
            cx,
        );
        let section = section.row(theme, "BitTorrent client", "", client_sel);
        if client == ClientKind::External {
            self.external_client_rows(section, theme, s, cx)
        } else {
            section
        }
    }

    /// The application that opens downloaded .torrent files.
    fn external_client_rows(
        &mut self,
        section: Section,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        let open = self.tor.open.clone();
        let mode_sel = select_box(
            theme,
            open.as_deref(),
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
        let app_input = self.tor.app_path.clone();
        let app_args = self.tor.app_args.clone();
        section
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
            .row(theme, "Application", "", mode_sel)
            .when(s.download.external.mode == ExternalMode::Custom, |el| {
                el.row(
                    theme,
                    "Application path",
                    "",
                    self.path_field(theme, &app_input, false, cx)
                        .into_any_element(),
                )
                .row(
                    theme,
                    "Extra arguments",
                    "Passed before the torrent path.",
                    self.field(theme, &app_args, None).into_any_element(),
                )
            })
            .child(div().px(px(SETTINGS_ROW_PAD_X)).py(px(6.0)).child(caption(
                theme,
                "Folder selection is supported by aria2, Deluge (deluge-console), PicoTorrent, \
                 qBittorrent, Transmission (transmission-remote), and \u{b5}Torrent.",
            )))
    }

    /// Magnet links, the .torrent folder, the subfolder template and the archive limit (11.5).
    fn download_advanced_rows(
        &mut self,
        section: Section,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        let (advanced_open, advanced) = self.fold_trigger("tor-dl-advanced", cx);
        section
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
            .advanced()
            .row(
                theme,
                ".torrent files folder",
                "Leave empty to use the data folder.",
                self.path_field(theme, &self.tor.torrent_dir, true, cx)
                    .into_any_element(),
            )
            .advanced()
            .row(
                theme,
                "Subfolder template",
                "Variables: %title%, %romaji%, %english%, %native%, %year%.",
                self.field(theme, &self.tor.subfolder_template, None)
                    .into_any_element(),
            )
            .advanced()
            .row(
                theme,
                "History limit",
                "Maximum downloaded torrents to remember (0 = this session only).",
                self.field(theme, &self.tor.archive_limit, Some(100.0))
                    .into_any_element(),
            )
            .advanced()
            .fold(advanced_open, "Advanced", None, advanced)
    }

    /// Clients (11.4): which client, and the settings of that one.
    fn tor_clients_sections(
        &mut self,
        theme: &Theme,
        s: &TorrentSettings,
        message: Option<String>,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        let client = s.download.client;
        let section = Section::new("Client")
            .keywords("built-in qbittorrent transmission external start launch executable")
            .when_some(message, |s, m| s.notice(caption(theme, m)));
        let mut section = self.download_client_rows(section, theme, s, cx);
        // The other two have no program to start.
        if matches!(client, ClientKind::QBittorrent | ClientKind::Transmission) {
            section = section.row(
                theme,
                &format!("Start {} automatically", client.label()),
                "When off, downloads wait until the client is running.",
                self.tor_toggle(
                    theme,
                    "st-start-client",
                    s.download.start_client,
                    |s, v| s.download.start_client = v,
                    cx,
                ),
            );
        }
        let mut sections = vec![section];
        match client {
            ClientKind::Builtin => sections.push(self.builtin_section(theme, s, cx)),
            ClientKind::QBittorrent => sections.push(self.qbt_section(theme, s, cx)),
            ClientKind::Transmission => sections.push(self.transmission_section(theme, s, cx)),
            ClientKind::External => {}
        }
        sections
    }

    /// The built-in client (15.6, #361): limits, seeding and how others reach it.
    fn builtin_section(
        &mut self,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        let f = self.tor.clone();
        let b = &s.clients.builtin;
        let seed_sel = select_box(
            theme,
            f.open.as_deref(),
            "st-bi-seed",
            200.0,
            &b.seed_ratio_percent,
            seed_ratios(b.seed_ratio_percent),
            |this, v, _, cx| this.tor_set(cx, |s| s.clients.builtin.seed_ratio_percent = v),
            cx,
        );
        let (advanced_open, advanced) = self.fold_trigger("tor-bi-advanced", cx);
        Section::new("Built-in")
            .keywords("speed bandwidth seed ratio upload port upnp router peers")
            .row(
                theme,
                "Download limit (KiB/s)",
                "",
                self.field(theme, &f.bi_down, Some(110.0))
                    .into_any_element(),
            )
            .row(
                theme,
                "Upload limit (KiB/s)",
                "",
                self.field(theme, &f.bi_up, Some(110.0)).into_any_element(),
            )
            .row(theme, "Stop seeding at", "", seed_sel)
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
            .row(
                theme,
                "Open a port on the router (UPnP)",
                "More peers, but others can connect to you from the internet.",
                self.tor_toggle(
                    theme,
                    "st-bi-upnp",
                    b.upnp,
                    |s, v| s.clients.builtin.upnp = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Port",
                "",
                self.field(theme, &f.bi_port, Some(110.0))
                    .into_any_element(),
            )
            .advanced()
            .row(
                theme,
                "Peers per torrent",
                "",
                self.field(theme, &f.bi_peers, Some(110.0))
                    .into_any_element(),
            )
            .advanced()
            .fold(advanced_open, "Advanced", None, advanced)
    }

    /// qBittorrent: setup helper, address, login, category, tags, executable, options and test.
    fn qbt_section(
        &mut self,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        let f = self.tor.clone();
        let qbt = &s.clients.qbittorrent;
        let qbt_test = self.tor.qbt_test.clone();
        let qbt_exe_hint = exe_hint(&qbt.path, &f.qbt_found, "Web UI");
        Section::new("qBittorrent")
            .keywords("qbittorrent web ui password executable category tags install setup")
            .row(
                theme,
                "Check my qBittorrent setup",
                "",
                btn_ghost(theme, "Check setup…")
                    .id("st-qbt-setup")
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(super::SettingsEvent::OpenSetupHelper(
                            crate::setup_helper::Tool::QBittorrent,
                        ));
                    }))
                    .into_any_element(),
            )
            .row(
                theme,
                "Web UI address",
                "Enable Web UI in qBittorrent's settings.",
                div()
                    .flex_1()
                    .max_w(px(560.0))
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(6.0))
                    .child(self.field(theme, &f.qbt_host, None))
                    .child(self.field(theme, &f.qbt_port, Some(90.0)))
                    .into_any_element(),
            )
            .row(
                theme,
                "Login",
                "",
                div()
                    .flex_1()
                    .max_w(px(560.0))
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(6.0))
                    .child(self.field(theme, &f.qbt_user, None))
                    .child(self.field(theme, &f.qbt_pass, None))
                    .child(
                        btn_ghost(theme, "Clear password")
                            .id("st-qbt-clear")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_client_password(QBT_SECRET, cx)
                            })),
                    )
                    .into_any_element(),
            )
            .row(
                theme,
                "Category",
                "",
                self.field(theme, &f.qbt_category, None).into_any_element(),
            )
            .row(theme, "Tags", "", self.qbt_tag_editor(theme, &qbt.tags, cx))
            .row(
                theme,
                "Executable",
                &qbt_exe_hint,
                self.path_field(theme, &f.qbt_path, false, cx)
                    .into_any_element(),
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
            .row(
                theme,
                "Test connection",
                qbt_test.as_deref().unwrap_or(""),
                btn_ghost(theme, "Test")
                    .id("st-qbt-test")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.test_client(ClientKind::QBittorrent, window, cx)
                    }))
                    .into_any_element(),
            )
    }

    /// Transmission: address, login, executable, HTTPS and test.
    fn transmission_section(
        &mut self,
        theme: &Theme,
        s: &TorrentSettings,
        cx: &mut Context<Self>,
    ) -> Section {
        let tr_test = self.tor.tr_test.clone();
        let f = self.tor.clone();
        let tr = &s.clients.transmission;
        let tr_exe_hint = exe_hint(&tr.path, &f.tr_found, "RPC");
        Section::new("Transmission")
            .keywords("transmission rpc password executable https")
            .row(
                theme,
                "RPC address",
                "",
                div()
                    .flex_1()
                    .max_w(px(560.0))
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(6.0))
                    .child(self.field(theme, &f.tr_host, None))
                    .child(self.field(theme, &f.tr_port, Some(90.0)))
                    .into_any_element(),
            )
            .row(
                theme,
                "Login",
                "",
                div()
                    .flex_1()
                    .max_w(px(560.0))
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(6.0))
                    .child(self.field(theme, &f.tr_user, None))
                    .child(self.field(theme, &f.tr_pass, None))
                    .child(
                        btn_ghost(theme, "Clear password")
                            .id("st-tr-clear")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_client_password(TRANSMISSION_SECRET, cx)
                            })),
                    )
                    .into_any_element(),
            )
            .row(
                theme,
                "Executable",
                &tr_exe_hint,
                self.path_field(theme, &f.tr_path, false, cx)
                    .into_any_element(),
            )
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
            .row(
                theme,
                "Test connection",
                tr_test.as_deref().unwrap_or(""),
                btn_ghost(theme, "Test")
                    .id("st-tr-test")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.test_client(ClientKind::Transmission, window, cx)
                    }))
                    .into_any_element(),
            )
    }
}

/// The text of a number whose 0 is the field's placeholder.
fn unless_zero(n: u32) -> String {
    if n == 0 { String::new() } else { n.to_string() }
}

/// The choices for "Stop seeding at", with the saved one when it is none of them.
fn seed_ratios(saved: Option<u32>) -> Vec<(Option<u32>, SharedString)> {
    let mut percents = vec![0, 100, 200];
    percents.extend(saved);
    percents.sort_unstable();
    percents.dedup();
    let label = |p: u32| match p {
        0 => "Don't seed".into(),
        p => SharedString::from(format!("Ratio {}", f64::from(p) / 100.0)),
    };
    percents
        .into_iter()
        .map(|p| (Some(p), label(p)))
        .chain([(None, "Never".into())])
        .collect()
}

/// The hint below a client's executable. #285, TOR-13: an empty path uses the executable found
/// on this computer.
fn exe_hint(typed: &str, found: &Option<String>, unreachable: &str) -> String {
    if !typed.trim().is_empty() {
        return format!("Launched automatically if {unreachable} is unreachable.");
    }
    match found {
        Some(p) => format!("Auto-detected: {p}"),
        None => "Not found automatically. Choose an executable so Seiton can launch it.".into(),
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
    fn seed_ratio_choices_keep_a_saved_value() {
        let labels = |saved| {
            seed_ratios(saved)
                .into_iter()
                .map(|(_, l)| l.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            labels(Some(100)),
            ["Don't seed", "Ratio 1", "Ratio 2", "Never"]
        );
        assert_eq!(
            labels(Some(150)),
            ["Don't seed", "Ratio 1", "Ratio 1.5", "Ratio 2", "Never"]
        );
        assert_eq!(labels(None).len(), 4);
    }
}
