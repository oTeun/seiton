//! Settings > Torrents (SET-TOR-01..03, SET-ADV-02 torrent part, DATA-07 torrent part):
//! discovery (11.1), downloads (11.2), clients with keyring passwords and Test (11.4),
//! filters (11.3, `torrents_filters.rs`), advanced values (11.5) and the torrent caches
//! (11.6). Values save immediately; text fields save with their card's Save button.

use gpui::{
    AnyElement, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, PathPromptOptions, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_torrent::TorrentSettings;
use seiton_torrent::model::FeedSource;
use seiton_torrent::settings::{ClientKind, ExternalMode, NewAction, SortBy, SortOrder};
use seiton_torrent::util::format_size;
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::input::text_input;
use seiton_ui::theme::Theme;
use seiton_ui::toggle::toggle_switch;

use super::section_title;
use super::settings::{setting_row, settings_card};
use super::text_field;
use super::torrents::{caption, read_input, select_box, set_input};
use crate::shell::Shell;
use crate::torrents::{QBT_SECRET, TRANSMISSION_SECRET};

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
    qbt_tags: Entity<InputState>,
    qbt_path: Entity<InputState>,
    tr_host: Entity<InputState>,
    tr_port: Entity<InputState>,
    tr_user: Entity<InputState>,
    tr_pass: Entity<InputState>,
    tr_path: Entity<InputState>,
    feed_test: Option<String>,
    qbt_test: Option<String>,
    tr_test: Option<String>,
    message: Option<String>,
    cache: Option<seiton_torrent::service::CacheStats>,
}

fn masked(window: &mut Window, cx: &mut Context<Shell>, placeholder: &str) -> Entity<InputState> {
    use gpui::AppContext as _;
    let placeholder = placeholder.to_string();
    cx.new(|cx| {
        InputState::new(window, cx)
            .masked(true)
            .placeholder(placeholder)
    })
}

impl TorSettingsForm {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        Self {
            interval: text_field(window, cx, "60"),
            custom_name: text_field(window, cx, "Name"),
            custom_url: text_field(
                window,
                cx,
                "https://example.org/rss (use %title% for search)",
            ),
            search_override: text_field(window, cx, "Custom search URL with %title%"),
            fallback_folder: text_field(window, cx, "Download folder"),
            app_path: text_field(window, cx, "Path to the torrent application"),
            app_args: text_field(window, cx, "Extra arguments"),
            archive_limit: text_field(window, cx, "1000"),
            torrent_dir: text_field(window, cx, "Default: the data folder"),
            subfolder_template: text_field(window, cx, "%romaji%"),
            qbt_host: text_field(window, cx, "127.0.0.1"),
            qbt_port: text_field(window, cx, "8080"),
            qbt_user: text_field(window, cx, "Username"),
            qbt_pass: masked(window, cx, "Password (stored in the system keyring)"),
            qbt_category: text_field(window, cx, "Category"),
            qbt_tags: text_field(window, cx, "Tags, comma-separated"),
            qbt_path: text_field(window, cx, "qbittorrent executable (optional)"),
            tr_host: text_field(window, cx, "127.0.0.1"),
            tr_port: text_field(window, cx, "9091"),
            tr_user: text_field(window, cx, "Username"),
            tr_pass: masked(window, cx, "Password (stored in the system keyring)"),
            tr_path: text_field(window, cx, "transmission executable (optional)"),
            feed_test: None,
            qbt_test: None,
            tr_test: None,
            message: None,
            cache: None,
        }
    }
}

impl Shell {
    /// Load the torrent settings into the fields (Settings page opened).
    pub(crate) fn sync_torrent_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Opening the settings discards an unsaved filter working copy.
        self.state.update(cx, |st, _| {
            st.refresh_torrent_settings();
            st.torrent.filters = st.services.torrents.filters();
        });
        self.pages.torrents.filters.working = None;
        let (s, stats) = self.state.update(cx, |st, _| {
            (
                st.torrent.settings.clone(),
                st.services.torrents.cache_stats(),
            )
        });
        let f = &self.pages.torrents.settings;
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
            (&f.qbt_tags, s.clients.qbittorrent.tags.clone()),
            (&f.qbt_path, s.clients.qbittorrent.path.clone()),
            (&f.tr_host, s.clients.transmission.host.clone()),
            (&f.tr_port, s.clients.transmission.port.to_string()),
            (&f.tr_user, s.clients.transmission.username.clone()),
            (&f.tr_path, s.clients.transmission.path.clone()),
        ];
        let pairs: Vec<_> = pairs.into_iter().map(|(e, v)| (e.clone(), v)).collect();
        for (e, v) in pairs {
            set_input(&e, v, window, cx);
        }
        self.pages.torrents.settings.cache = Some(stats);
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
        self.pages.torrents.settings.message = Some(m.into());
        cx.notify();
    }

    fn save_discovery_fields(&mut self, cx: &mut Context<Self>) {
        let f = &self.pages.torrents.settings;
        let interval = read_input(&f.interval, cx);
        let search = read_input(&f.search_override, cx);
        match interval.parse::<u32>() {
            Ok(n) if (10..=3600).contains(&n) => {
                self.tor_set(cx, |s| {
                    s.discovery.check_interval_min = n;
                    s.discovery.search_url_override = search;
                });
                self.tor_message("Discovery settings saved.", cx);
            }
            _ => self.tor_message("The interval must be 10 to 3600 minutes.", cx),
        }
    }

    fn add_custom_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let f = &self.pages.torrents.settings;
        let (name_e, url_e) = (f.custom_name.clone(), f.custom_url.clone());
        let name = read_input(&name_e, cx);
        let url = read_input(&url_e, cx);
        if !url.starts_with("http://") && !url.starts_with("https://") {
            self.tor_message("Enter an http(s) feed URL.", cx);
            return;
        }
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
        self.pages.torrents.settings.feed_test = Some("Testing...".into());
        let task = gpui_tokio::Tokio::spawn(cx, async move { svc.test_feed(&url).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.pages.torrents.settings.feed_test = Some(match r {
                    Ok(Ok(t)) => format!(
                        "{} items ({}), first: {}",
                        t.item_count,
                        t.kind.as_str(),
                        t.first_title.unwrap_or_default()
                    ),
                    Ok(Err(e)) => e,
                    Err(e) => e.to_string(),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save_clients(&mut self, cx: &mut Context<Self>) {
        let f = &self.pages.torrents.settings;
        let r = |e: &Entity<InputState>| read_input(e, cx);
        let (qh, qp, qu, qc, qt, qx) = (
            r(&f.qbt_host),
            r(&f.qbt_port),
            r(&f.qbt_user),
            r(&f.qbt_category),
            r(&f.qbt_tags),
            r(&f.qbt_path),
        );
        let (th, tp, tu, tx) = (r(&f.tr_host), r(&f.tr_port), r(&f.tr_user), r(&f.tr_path));
        let (qpass, tpass) = (r(&f.qbt_pass), r(&f.tr_pass));
        let (Ok(qp), Ok(tp)) = (qp.parse::<u16>(), tp.parse::<u16>()) else {
            self.tor_message("Ports must be numbers from 1 to 65535.", cx);
            return;
        };
        self.tor_set(cx, |s| {
            let q = &mut s.clients.qbittorrent;
            (q.host, q.port, q.username, q.category, q.tags, q.path) = (qh, qp, qu, qc, qt, qx);
            let t = &mut s.clients.transmission;
            (t.host, t.port, t.username, t.path) = (th, tp, tu, tx);
        });
        let mut msg = "Client settings saved.".to_string();
        for (account, value) in [(QBT_SECRET, &qpass), (TRANSMISSION_SECRET, &tpass)] {
            if value.is_empty() {
                continue;
            }
            if let Err(e) = seiton_platform::secrets::save_secret(account, value) {
                msg = format!("Could not store the password in the keyring: {e}");
            }
        }
        if !qpass.is_empty() || !tpass.is_empty() {
            self.state
                .read(cx)
                .services
                .torrents
                .set_client_secrets(crate::torrents::load_secrets());
        }
        self.tor_message(msg, cx);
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
            .set_client_secrets(crate::torrents::load_secrets());
        self.tor_message(msg, cx);
    }

    fn test_client(&mut self, kind: ClientKind, window: &mut Window, cx: &mut Context<Self>) {
        // Use the typed fields: save first so the test sees them.
        self.save_clients(cx);
        let f = &self.pages.torrents.settings;
        let (qp, tp) = (f.qbt_pass.clone(), f.tr_pass.clone());
        set_input(&qp, "", window, cx);
        set_input(&tp, "", window, cx);
        let svc = self.state.read(cx).services.torrents.clone();
        let slot = move |this: &mut Shell, v: Option<String>| match kind {
            ClientKind::QBittorrent => this.pages.torrents.settings.qbt_test = v,
            _ => this.pages.torrents.settings.tr_test = v,
        };
        slot(self, Some("Testing...".into()));
        let task = gpui_tokio::Tokio::spawn(cx, async move { svc.test_client(kind).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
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

    fn pick_folder_into(
        &mut self,
        input: Entity<InputState>,
        files: bool,
        then: Option<fn(&mut Shell, &mut Context<Shell>)>,
        cx: &mut Context<Self>,
    ) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files,
            directories: !files,
            multiple: false,
            prompt: Some(if files { "Select" } else { "Select Folder" }.into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(p) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                set_input(&input, p.display().to_string(), window, cx);
                if let Some(f) = then {
                    f(this, cx);
                }
            });
        })
        .detach();
    }

    fn save_download_fields(&mut self, cx: &mut Context<Self>) {
        let f = &self.pages.torrents.settings;
        let (folder, path, args, dir, tpl, limit) = (
            read_input(&f.fallback_folder, cx),
            read_input(&f.app_path, cx),
            read_input(&f.app_args, cx),
            read_input(&f.torrent_dir, cx),
            read_input(&f.subfolder_template, cx),
            read_input(&f.archive_limit, cx),
        );
        let Ok(limit) = limit.parse::<u32>() else {
            self.tor_message("The archive limit must be a number.", cx);
            return;
        };
        self.tor_set(cx, |s| {
            s.download.fallback_folder = folder;
            s.download.external.path = path;
            s.download.external.extra_args = args;
            s.download.torrent_file_dir = dir;
            s.download.subfolder_template = if tpl.is_empty() {
                "%romaji%".into()
            } else {
                tpl
            };
            s.filter.archive_limit = limit;
        });
        self.tor_message("Download settings saved.", cx);
    }

    pub(crate) fn settings_torrents(
        &mut self,
        theme: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (s, sources) = {
            let t = &self.state.read(cx).torrent;
            (t.settings.clone(), t.sources.clone())
        };
        let open = self.pages.torrents.open.clone();
        let f = &self.pages.torrents.settings;
        let (feed_test, qbt_test, tr_test, message, cache) = (
            f.feed_test.clone(),
            f.qbt_test.clone(),
            f.tr_test.clone(),
            f.message.clone(),
            f.cache.clone(),
        );
        let field = |e: &Entity<InputState>, w: f32| {
            div()
                .w(px(w))
                .child(text_input(theme, e))
                .into_any_element()
        };

        // ---- discovery (11.1) ----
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
        let new_action = select_box(
            theme,
            open.as_deref(),
            "st-new-action",
            200.0,
            &s.discovery.new_action,
            vec![
                (NewAction::Notify, "Notify me".into()),
                (NewAction::Download, "Download immediately".into()),
            ],
            |this, v, _, cx| this.tor_set(cx, |s| s.discovery.new_action = v),
            cx,
        );
        let notify_on = self.state.read(cx).settings.notifications.torrents;
        let custom_sources: Vec<FeedSource> =
            sources.iter().filter(|s| !s.builtin).cloned().collect();
        let mut discovery = settings_card(theme)
            .child(setting_row(
                theme,
                "RSS feed for checking new releases",
                "Nyaa is the default. Test fetches the feed once.",
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .child(source_sel)
                    .child(
                        btn_ghost(theme, "Test")
                            .id("st-test-feed")
                            .on_click(cx.listener(|this, _, _, cx| this.test_current_feed(cx))),
                    )
                    .into_any_element(),
            ))
            .children(feed_test.map(|t| div().px(px(16.0)).py(px(6.0)).child(caption(theme, t))))
            .child(setting_row(
                theme,
                "RSS feed for searching releases for a title",
                "Used by the search box on the Torrents page.",
                search_sel,
            ))
            .child(setting_row(
                theme,
                "Custom search URL",
                "Overrides the search feed when set; %title% is replaced by the title.",
                field(&self.pages.torrents.settings.search_override, 320.0),
            ))
            .child(setting_row(
                theme,
                "Check new torrents automatically",
                "Check the feed in the background.",
                self.tor_toggle(
                    theme,
                    "st-auto",
                    s.discovery.auto_check,
                    |s, v| s.discovery.auto_check = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Interval (minutes)",
                "10 to 3600 minutes.",
                field(&self.pages.torrents.settings.interval, 100.0),
            ))
            .child(setting_row(
                theme,
                "When there are new torrents",
                "Notify, or download the selected torrents at once.",
                new_action,
            ))
            .child(setting_row(
                theme,
                "Torrent notifications",
                "Desktop notifications for new torrents, the auto-downloader and download errors.",
                toggle_switch(theme, "st-notify", notify_on)
                    .id("st-notify-sw")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |s, _| {
                            s.settings.notifications.torrents = !notify_on;
                            s.save_settings();
                        });
                        cx.notify();
                    }))
                    .into_any_element(),
            ))
            .child(
                div()
                    .px(px(16.0))
                    .py(px(8.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .child(
                        btn_primary(theme, "Save")
                            .id("st-save-discovery")
                            .on_click(cx.listener(|this, _, _, cx| this.save_discovery_fields(cx))),
                    ),
            );
        for src in custom_sources {
            let id = src.id.clone();
            discovery = discovery.child(setting_row(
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
            ));
        }
        discovery = discovery.child(setting_row(
            theme,
            "Add a custom feed",
            "Any RSS feed; a URL with %title% can also search.",
            div()
                .flex()
                .flex_row()
                .gap(px(6.0))
                .child(field(&self.pages.torrents.settings.custom_name, 110.0))
                .child(field(&self.pages.torrents.settings.custom_url, 240.0))
                .child(btn_ghost(theme, "Add").id("st-add-feed").on_click(
                    cx.listener(|this, _, window, cx| this.add_custom_source(window, cx)),
                ))
                .into_any_element(),
        ));

        // ---- downloads (11.2) ----
        let client = s.download.client;
        let client_sel = select_box(
            theme,
            open.as_deref(),
            "st-client",
            260.0,
            &client,
            [
                ClientKind::External,
                ClientKind::QBittorrent,
                ClientKind::Transmission,
            ]
            .iter()
            .map(|k| (*k, SharedString::from(k.label())))
            .collect(),
            |this, v, _, cx| this.tor_set(cx, |s| s.download.client = v),
            cx,
        );
        let sort_sel = select_box(
            theme,
            open.as_deref(),
            "st-sort",
            200.0,
            &s.download.sort_by,
            vec![
                (SortBy::EpisodeNumber, "Sort by episode number".into()),
                (SortBy::ReleaseDate, "Sort by release date".into()),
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
                (SortOrder::Ascending, "In ascending order".into()),
                (SortOrder::Descending, "In descending order".into()),
            ],
            |this, v, _, cx| this.tor_set(cx, |s| s.download.sort_order = v),
            cx,
        );
        let mode_sel = select_box(
            theme,
            open.as_deref(),
            "st-ext-mode",
            260.0,
            &s.download.external.mode,
            vec![
                (
                    ExternalMode::Default,
                    "Default application for .torrent files".into(),
                ),
                (ExternalMode::Custom, "Custom application".into()),
            ],
            |this, v, _, cx| this.tor_set(cx, |s| s.download.external.mode = v),
            cx,
        );
        let use_folder = s.download.use_anime_folder;
        let fallback_on = use_folder && s.download.fallback_on_folder;
        let folder_input = self.pages.torrents.settings.fallback_folder.clone();
        let app_input = self.pages.torrents.settings.app_path.clone();
        let mut downloads = settings_card(theme)
            .child(setting_row(
                theme,
                "Download queue order",
                "How marked torrents are queued.",
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .child(sort_sel)
                    .child(order_sel)
                    .into_any_element(),
            ))
            .child(setting_row(
                theme,
                "Use anime folders as the download folder",
                "Torrents of a known anime go to its folder.",
                self.tor_toggle(
                    theme,
                    "st-anime-folder",
                    use_folder,
                    |s, v| s.download.use_anime_folder = v,
                    cx,
                ),
            ))
            .when(use_folder, |el| {
                el.child(setting_row(
                    theme,
                    "If no anime folder is set, use this folder instead",
                    "Otherwise the client's default folder is used.",
                    self.tor_toggle(
                        theme,
                        "st-fallback",
                        s.download.fallback_on_folder,
                        |s, v| s.download.fallback_on_folder = v,
                        cx,
                    ),
                ))
            })
            .when(fallback_on, |el| {
                el.child(setting_row(
                    theme,
                    "Download folder",
                    "",
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(6.0))
                        .child(field(&folder_input, 280.0))
                        .child(btn_ghost(theme, "...").id("st-browse-folder").on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.pick_folder_into(
                                    folder_input.clone(),
                                    false,
                                    Some(|this, cx| this.save_download_fields(cx)),
                                    cx,
                                )
                            }),
                        ))
                        .into_any_element(),
                ))
                .child(setting_row(
                    theme,
                    "Create a subfolder using the anime title as its name",
                    "Template below (default %romaji%).",
                    self.tor_toggle(
                        theme,
                        "st-subfolder",
                        s.download.create_subfolder,
                        |s, v| s.download.create_subfolder = v,
                        cx,
                    ),
                ))
            })
            .child(setting_row(
                theme,
                "BitTorrent client",
                "qBittorrent and Transmission are reached over their web interfaces.",
                client_sel,
            ));
        if client == ClientKind::External {
            downloads = downloads
                .child(setting_row(
                    theme,
                    "Open downloaded .torrent files",
                    "Hand torrents to the application below.",
                    self.tor_toggle(
                        theme,
                        "st-ext-open",
                        s.download.external.open,
                        |s, v| s.download.external.open = v,
                        cx,
                    ),
                ))
                .child(setting_row(theme, "Application", "", mode_sel))
                .when(s.download.external.mode == ExternalMode::Custom, |el| {
                    el.child(setting_row(
                        theme,
                        "Custom application",
                        "Executable and extra arguments.",
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(6.0))
                            .child(field(&app_input, 220.0))
                            .child(field(&self.pages.torrents.settings.app_args, 110.0))
                            .child(btn_ghost(theme, "...").id("st-browse-app").on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.pick_folder_into(
                                        app_input.clone(),
                                        true,
                                        Some(|this, cx| this.save_download_fields(cx)),
                                        cx,
                                    )
                                }),
                            ))
                            .into_any_element(),
                    ))
                })
                .child(div().px(px(16.0)).py(px(6.0)).child(caption(
                    theme,
                    "Note: The download folder is only supported by aria2, Deluge \
                     (deluge-console), PicoTorrent, qBittorrent, Transmission \
                     (transmission-remote) and uTorrent.",
                )));
        }
        downloads = downloads
            .child(setting_row(
                theme,
                "Use magnet links if available",
                "Advanced: prefer magnets over .torrent files.",
                self.tor_toggle(
                    theme,
                    "st-magnet",
                    s.download.use_magnet,
                    |s, v| s.download.use_magnet = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Download path for .torrent files",
                "Advanced: empty keeps them in the data folder.",
                field(&self.pages.torrents.settings.torrent_dir, 280.0),
            ))
            .child(setting_row(
                theme,
                "Subfolder name",
                "Advanced: format string for the anime subfolder.",
                field(&self.pages.torrents.settings.subfolder_template, 200.0),
            ))
            .child(setting_row(
                theme,
                "Archive limit",
                "Advanced: how many handled torrents to remember (0 = this session only).",
                field(&self.pages.torrents.settings.archive_limit, 100.0),
            ))
            .child(
                div()
                    .px(px(16.0))
                    .py(px(8.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .child(
                        btn_primary(theme, "Save")
                            .id("st-save-downloads")
                            .on_click(cx.listener(|this, _, _, cx| this.save_download_fields(cx))),
                    ),
            );

        // ---- clients (11.4) ----
        let f = self.pages.torrents.settings.clone();
        let qbt = &s.clients.qbittorrent;
        let tr = &s.clients.transmission;
        let clients = settings_card(theme)
            .child(setting_row(
                theme,
                "qBittorrent",
                "Web UI address and login. Enable the Web UI in qBittorrent's options.",
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .child(field(&f.qbt_host, 160.0))
                    .child(field(&f.qbt_port, 80.0))
                    .into_any_element(),
            ))
            .child(setting_row(
                theme,
                "qBittorrent login",
                "The password is kept in the system keyring.",
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .child(field(&f.qbt_user, 120.0))
                    .child(field(&f.qbt_pass, 180.0))
                    .child(btn_ghost(theme, "Clear").id("st-qbt-clear").on_click(
                        cx.listener(|this, _, _, cx| this.clear_client_password(QBT_SECRET, cx)),
                    ))
                    .into_any_element(),
            ))
            .child(setting_row(
                theme,
                "qBittorrent category and tags",
                "Optional.",
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .child(field(&f.qbt_category, 120.0))
                    .child(field(&f.qbt_tags, 180.0))
                    .into_any_element(),
            ))
            .child(setting_row(
                theme,
                "qBittorrent executable",
                "Started when the Web UI cannot be reached (optional).",
                field(&f.qbt_path, 300.0),
            ))
            .child(setting_row(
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
            ))
            .child(setting_row(
                theme,
                "Automatic Torrent Management",
                "Let qBittorrent choose the save path by category.",
                self.tor_toggle(
                    theme,
                    "st-qbt-tmm",
                    qbt.auto_tmm,
                    |s, v| s.clients.qbittorrent.auto_tmm = v,
                    cx,
                ),
            ))
            .child(setting_row(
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
            ))
            .child(setting_row(
                theme,
                "Test connection",
                qbt_test
                    .as_deref()
                    .unwrap_or("Saves the fields above, then connects."),
                btn_ghost(theme, "Test")
                    .id("st-qbt-test")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.test_client(ClientKind::QBittorrent, window, cx)
                    }))
                    .into_any_element(),
            ))
            .child(setting_row(
                theme,
                "Transmission",
                "RPC address and login.",
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .child(field(&f.tr_host, 160.0))
                    .child(field(&f.tr_port, 80.0))
                    .into_any_element(),
            ))
            .child(setting_row(
                theme,
                "Transmission login",
                "The password is kept in the system keyring.",
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .child(field(&f.tr_user, 120.0))
                    .child(field(&f.tr_pass, 180.0))
                    .child(
                        btn_ghost(theme, "Clear")
                            .id("st-tr-clear")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_client_password(TRANSMISSION_SECRET, cx)
                            })),
                    )
                    .into_any_element(),
            ))
            .child(setting_row(
                theme,
                "Transmission executable",
                "Started when RPC cannot be reached (optional).",
                field(&f.tr_path, 300.0),
            ))
            .child(setting_row(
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
            ))
            .child(setting_row(
                theme,
                "Test connection",
                tr_test
                    .as_deref()
                    .unwrap_or("Saves the fields above, then connects."),
                btn_ghost(theme, "Test")
                    .id("st-tr-test")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.test_client(ClientKind::Transmission, window, cx)
                    }))
                    .into_any_element(),
            ))
            .child(
                div()
                    .px(px(16.0))
                    .py(px(8.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .child(
                        btn_primary(theme, "Save")
                            .id("st-save-clients")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_clients(cx);
                                let f = &this.pages.torrents.settings;
                                let (a, b) = (f.qbt_pass.clone(), f.tr_pass.clone());
                                set_input(&a, "", window, cx);
                                set_input(&b, "", window, cx);
                            })),
                    ),
            );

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
                    this.pages.torrents.settings.cache = Some(svc.cache_stats());
                    cx.notify();
                }))
                .into_any_element()
        };
        let caches = settings_card(theme)
            .child(setting_row(
                theme,
                "Torrent files",
                &format!(
                    "{} item(s), {}",
                    stats.torrent_files.0,
                    format_size(stats.torrent_files.1)
                ),
                clear("st-clear-files", 0, cx),
            ))
            .child(setting_row(
                theme,
                "Torrent history",
                &format!("{} item(s)", stats.history),
                clear("st-clear-history", 1, cx),
            ))
            .child(setting_row(
                theme,
                "Torrent feed cache",
                &format!(
                    "{} item(s), {}. Offline, this is the only copy of the feed.",
                    stats.feed_cache.0,
                    format_size(stats.feed_cache.1)
                ),
                clear("st-clear-feeds", 2, cx),
            ))
            .child(setting_row(
                theme,
                "Torrent search cache",
                &format!(
                    "{} item(s), {}",
                    stats.search_cache.0,
                    format_size(stats.search_cache.1)
                ),
                clear("st-clear-search", 3, cx),
            ));

        let filters = self.torrent_filters_section(theme, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(section_title(theme, "Torrents · Discovery"))
            .child(discovery)
            .children(message.map(|m| caption(theme, m)))
            .child(section_title(theme, "Torrents · Downloads"))
            .child(downloads)
            .child(section_title(theme, "Torrents · Clients"))
            .child(clients)
            .child(section_title(theme, "Torrents · Filters"))
            .child(filters)
            .child(section_title(theme, "Torrents · Cache"))
            .child(caches)
    }
}
