//! Settings > Network & Storage: connection state and the proxy (SET-ADV-01), cache sizes with
//! Clear and their lifetimes (SET-CAC-01), and the history size (HIST-04). Also holds the text fields of the
//! Library and Playback pages ([`MoreForm`]).

use gpui::{
    AnyElement, AppContext as _, Context, ElementId, Entity, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_store::settings::{ProxyKind, ProxySettings};
use seiton_store::{CacheKind, CacheSize, CacheTtls, Settings};
use seiton_ui::button::btn_ghost;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{float, popover_card, select_row, select_trigger};
use seiton_ui::theme::{Theme, ink, layout};
use seiton_ui::typography::ui_size;

use super::SettingsView;
use super::kit::Section;
use super::{bind, validate};
use crate::state::OrLog;

/// HIST-04 choices (0 = keep everything).
const HISTORY_LIMITS: [(u32, &str); 5] = [
    (0, "Keep everything"),
    (100, "100 items"),
    (500, "500 items"),
    (1000, "1000 items"),
    (5000, "5000 items"),
];

/// Text fields of the recognition, mpv and proxy settings.
pub struct MoreForm {
    pub poll: Entity<InputState>,
    pub delay: Entity<InputState>,
    pub percent: Entity<InputState>,
    pub mpv_path: Entity<InputState>,
    pub mpv_ipc: Entity<InputState>,
    pub mpv_args: Entity<InputState>,
    pub proxy_host: Entity<InputState>,
    pub proxy_port: Entity<InputState>,
    pub proxy_user: Entity<InputState>,
    pub proxy_pass: Entity<InputState>,
    /// Storage rows, read when Settings opens and after a clear (#125).
    pub cache_sizes: Vec<(CacheKind, CacheSize)>,
}

impl MoreForm {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let field = |p: &str, window: &mut Window, cx: &mut Context<SettingsView>| {
            crate::pages::text_field(window, cx, p)
        };
        let pass = {
            let placeholder = "Password";
            cx.new_input(window, placeholder, true)
        };
        let f = Self {
            poll: field("3", window, cx),
            delay: field("Off", window, cx),
            percent: field("85", window, cx),
            mpv_path: field("mpv (on PATH)", window, cx),
            mpv_ipc: field("seiton-mpv", window, cx),
            mpv_args: field("--fs --volume=80", window, cx),
            proxy_host: field("Host", window, cx),
            proxy_port: field("Port", window, cx),
            proxy_user: field("Username", window, cx),
            proxy_pass: pass,
            cache_sizes: Vec::new(),
        };
        bind(
            window,
            cx,
            &f.poll,
            |t: &str| validate::number(t, 1, 60),
            |this, v, _, cx| this.update_settings(cx, |s| s.recognition.poll_interval_secs = v),
        );
        bind(
            window,
            cx,
            &f.percent,
            |t: &str| validate::number(t, 1, 100),
            |this, v, _, cx| {
                this.update_settings(cx, |s| s.recognition.percent_threshold = v as u8)
            },
        );
        // #36: empty turns the countdown off, 0 updates at once.
        bind(
            window,
            cx,
            &f.delay,
            |t: &str| validate::optional_number(t, 0, 3600),
            |this, v, _, cx| this.update_settings(cx, |s| s.recognition.update_delay_secs = v),
        );
        bind(
            window,
            cx,
            &f.mpv_path,
            validate::optional_file,
            |this, v, _, cx| {
                this.update_settings(cx, |s| s.mpv.path = (!v.is_empty()).then(|| v.into()))
            },
        );
        bind(
            window,
            cx,
            &f.mpv_ipc,
            validate::trimmed,
            |this, v, _, cx| {
                this.update_settings(cx, |s| {
                    s.mpv.ipc_name = if v.is_empty() { "seiton-mpv".into() } else { v }
                })
            },
        );
        bind(window, cx, &f.mpv_args, validate::raw, |this, v, _, cx| {
            this.update_settings(cx, |s| {
                s.mpv.extra_args = v.split_whitespace().map(str::to_owned).collect()
            })
        });
        bind(
            window,
            cx,
            &f.proxy_host,
            validate::host,
            |this, v, _, cx| this.update_proxy(cx, |p| p.host = v),
        );
        bind(
            window,
            cx,
            &f.proxy_port,
            validate::optional_port,
            |this, v, _, cx| this.update_proxy(cx, |p| p.port = v),
        );
        bind(
            window,
            cx,
            &f.proxy_user,
            validate::trimmed,
            |this, v, _, cx| this.update_proxy(cx, |p| p.username = v),
        );
        bind(
            window,
            cx,
            &f.proxy_pass,
            validate::raw,
            |this, v, _, cx| this.store_proxy_password(v, cx),
        );
        f
    }

    /// Load the current values into the fields.
    pub fn sync_from(&self, s: &Settings, window: &mut Window, cx: &mut Context<SettingsView>) {
        let set = |e: &Entity<InputState>,
                   v: String,
                   window: &mut Window,
                   cx: &mut Context<SettingsView>| {
            e.update(cx, |i, cx| i.set_value(v, window, cx));
        };
        set(
            &self.poll,
            s.recognition.poll_interval_secs.to_string(),
            window,
            cx,
        );
        set(
            &self.delay,
            s.recognition
                .update_delay_secs
                .map_or(String::new(), |d| d.to_string()),
            window,
            cx,
        );
        set(
            &self.percent,
            s.recognition.percent_threshold.to_string(),
            window,
            cx,
        );
        set(
            &self.mpv_path,
            s.mpv
                .path
                .as_ref()
                .map_or(String::new(), |p| p.display().to_string()),
            window,
            cx,
        );
        set(&self.mpv_ipc, s.mpv.ipc_name.clone(), window, cx);
        set(&self.mpv_args, s.mpv.extra_args.join(" "), window, cx);
        set(&self.proxy_host, s.proxy.host.clone(), window, cx);
        set(
            &self.proxy_port,
            if s.proxy.port == 0 {
                String::new()
            } else {
                s.proxy.port.to_string()
            },
            window,
            cx,
        );
        set(&self.proxy_user, s.proxy.username.clone(), window, cx);
        set(&self.proxy_pass, s.proxy.password.clone(), window, cx);
    }
}

/// `cx.new_input(window, placeholder, masked)` for password fields.
trait NewInput {
    fn new_input(
        &mut self,
        window: &mut Window,
        placeholder: &str,
        masked: bool,
    ) -> Entity<InputState>;
}

impl NewInput for Context<'_, SettingsView> {
    fn new_input(
        &mut self,
        window: &mut Window,
        placeholder: &str,
        masked: bool,
    ) -> Entity<InputState> {
        let placeholder = placeholder.to_owned();
        use gpui::AppContext as _;
        self.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .masked(masked)
        })
    }
}

fn human_bytes(b: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = b as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// The lifetimes a cache can be set to (SET-CAC-01).
const TTL_CHOICES: [i64; 7] = [
    HOUR_SECS,
    6 * HOUR_SECS,
    DAY_SECS,
    3 * DAY_SECS,
    7 * DAY_SECS,
    14 * DAY_SECS,
    30 * DAY_SECS,
];
const HOUR_SECS: i64 = 3600;
const DAY_SECS: i64 = 24 * HOUR_SECS;

/// "1 hour", "6 hours", "1 day", "30 days"; anything else (an edited settings.json) in
/// minutes.
fn ttl_label(secs: i64) -> String {
    let plural = |n: i64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    if secs > 0 && secs % DAY_SECS == 0 {
        plural(secs / DAY_SECS, "day")
    } else if secs > 0 && secs % HOUR_SECS == 0 {
        plural(secs / HOUR_SECS, "hour")
    } else {
        plural((secs / 60).max(0), "minute")
    }
}

fn cache_label(k: CacheKind) -> &'static str {
    match k {
        CacheKind::Images => "Images",
        CacheKind::Metadata => "Anime metadata",
        CacheKind::Search => "Search results",
        CacheKind::Schedule => "Airing schedule",
        CacheKind::Mapping => "Episode mappings",
        CacheKind::History => "History log",
    }
}

impl SettingsView {
    /// Change the proxy; it is read at startup, so say so when it changed.
    fn update_proxy(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut ProxySettings)) {
        let before = self.state.read(cx).settings.proxy.clone();
        self.update_settings(cx, |s| f(&mut s.proxy));
        if self.state.read(cx).settings.proxy != before {
            self.state.update(cx, |s, _| {
                s.flash("Proxy saved; it applies after restarting Seiton.", false)
            });
        }
    }

    /// The proxy password goes to the OS keyring, not to settings.json (#249). The settings
    /// in memory keep it, for the field and for logging in again during this run.
    fn store_proxy_password(&mut self, password: String, cx: &mut Context<Self>) {
        if self.state.read(cx).settings.proxy.password == password {
            return;
        }
        match seiton_platform::secrets::save_secret(crate::services::PROXY_SECRET, &password) {
            // Stored: a copy an older version left in settings.json can go.
            Ok(()) => self.update_proxy(cx, |p| {
                p.password = password;
                p.legacy_password.clear();
            }),
            Err(e) => self.state.update(cx, |s, cx| {
                s.flash(
                    format!("Could not store the proxy password in the keyring: {e}"),
                    true,
                );
                cx.notify();
            }),
        }
    }

    fn clear_cache(&mut self, kind: CacheKind, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            match s.services.store.clear_cache(kind) {
                Ok(files) => {
                    for f in files {
                        let _ = std::fs::remove_file(f);
                    }
                    if kind == CacheKind::Images {
                        s.posters.clear(cx);
                        s.stills.clear(cx);
                        s.thumbs.clear();
                    }
                    s.refresh_log();
                    s.off_list.clear();
                    s.titles_version += 1;
                    s.reload_airing();
                    s.data_version += 1;
                    s.flash(format!("{} cleared.", cache_label(kind)), false);
                }
                Err(e) => s.flash(format!("Could not clear: {e}"), true),
            }
            cx.notify();
        });
        self.load_cache_sizes(cx);
    }

    /// Read the Storage rows off the UI thread.
    pub(crate) fn load_cache_sizes(&mut self, cx: &mut Context<Self>) {
        let store = self.state.read(cx).services.store.clone();
        let read = cx.background_spawn(async move { store.cache_sizes() });
        cx.spawn(async move |this, cx| {
            let sizes = read.await.or_log("the cache sizes");
            let _ = this.update(cx, |this, cx| {
                this.form.more.cache_sizes = sizes;
                cx.notify();
            });
        })
        .detach();
    }

    /// A cache lifetime select (SET-CAC-01): `field` picks the TTL it changes.
    fn ttl_select(
        &mut self,
        theme: &Theme,
        key: &'static str,
        current: i64,
        field: fn(&mut CacheTtls) -> &mut i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.select_open == Some(key);
        div()
            .relative()
            .w(px(170.0))
            .child(
                select_trigger(theme, ttl_label(current), open)
                    .id(ElementId::from(SharedString::from(format!("{key}-select"))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_open = if this.select_open == Some(key) {
                            None
                        } else {
                            Some(key)
                        };
                        cx.notify();
                    })),
            )
            .when(open, |el| {
                let card = popover_card(theme)
                    .w(px(170.0))
                    .children(TTL_CHOICES.map(|v| {
                        select_row(theme, ttl_label(v), v == current)
                            .id(ElementId::from(SharedString::from(format!("{key}-{v}"))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_open = None;
                                this.state.update(cx, |s, cx| {
                                    *field(&mut s.settings.cache) = v;
                                    s.save_settings();
                                    cx.notify();
                                });
                            }))
                    }));
                el.child(float(
                    "ttl-menu",
                    card,
                    34.0,
                    SettingsView::dismiss_select(cx),
                ))
            })
            .into_any_element()
    }

    fn history_limit_select(
        &mut self,
        theme: &Theme,
        current: u32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const KEY: &str = "history-limit";
        let open = self.select_open == Some(KEY);
        let label = HISTORY_LIMITS
            .iter()
            .find(|(v, _)| *v == current)
            .map_or_else(|| format!("{current} items"), |(_, l)| l.to_string());
        div()
            .relative()
            .w(px(170.0))
            .child(
                select_trigger(theme, label, open)
                    .id("history-limit-select")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.select_open = if this.select_open == Some(KEY) {
                            None
                        } else {
                            Some(KEY)
                        };
                        cx.notify();
                    })),
            )
            .when(open, |el| {
                let card = popover_card(theme)
                    .w(px(170.0))
                    .children(HISTORY_LIMITS.map(|(v, l)| {
                        select_row(theme, l, v == current)
                            .id(ElementId::from(SharedString::from(format!(
                                "history-limit-{v}"
                            ))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_open = None;
                                this.state.update(cx, |s, cx| {
                                    s.settings.history.limit = v;
                                    s.save_settings();
                                    crate::system::trim_history(s, v);
                                    s.data_version += 1;
                                    cx.notify();
                                });
                                this.load_cache_sizes(cx);
                            }))
                    }));
                el.child(float(
                    "history-limit-menu",
                    card,
                    34.0,
                    SettingsView::dismiss_select(cx),
                ))
            })
            .into_any_element()
    }

    pub(super) fn settings_network(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        let s = self.state.read(cx).settings.clone();
        let offline = self.state.read(cx).connectivity == seiton_sync::Connectivity::Offline;
        let sizes = self.form.more.cache_sizes.clone();
        let f = &self.form.more;
        let (host, port, user, pass) = (
            f.proxy_host.clone(),
            f.proxy_port.clone(),
            f.proxy_user.clone(),
            f.proxy_pass.clone(),
        );

        // ---- proxy ----
        let kind = self.setting_segmented(
            theme,
            "proxy-kind",
            &[
                (ProxyKind::None, "System default"),
                (ProxyKind::Http, "HTTP"),
                (ProxyKind::Socks5, "SOCKS5"),
            ],
            s.proxy.kind,
            |s, v| s.proxy.kind = v,
            cx,
        );
        let network = Section::new("Network")
            .keywords("proxy online offline connection")
            .row(
                theme,
                "Connection",
                "",
                // Offline is a normal state: a grey chip, never a warning.
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(8.0))
                    .py(px(1.0))
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .bg(ink(0.06))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(
                        icon(if offline { Icon::Offline } else { Icon::Check })
                            .size(px(12.0))
                            .text_color(if offline {
                                theme.text_faint
                            } else {
                                theme.success
                            }),
                    )
                    .child(if offline { "Offline" } else { "Online" })
                    .into_any_element(),
            )
            .row(
                theme,
                "Proxy",
                "Used for AniList, AniZip and images. Applies after restarting Seiton.",
                kind,
            )
            .when(s.proxy.kind != ProxyKind::None, |sec| {
                sec.row(
                    theme,
                    "Proxy server",
                    "Host and port.",
                    div()
                        .flex_1()
                        .max_w(px(560.0))
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap(px(8.0))
                        .child(self.field(theme, &host, None))
                        .child(self.field(theme, &port, Some(90.0)))
                        .into_any_element(),
                )
                .row(
                    theme,
                    "Proxy authentication",
                    "Optional.",
                    div()
                        .flex_1()
                        .max_w(px(560.0))
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap(px(8.0))
                        .child(self.field(theme, &user, None))
                        .child(self.field(theme, &pass, None))
                        .into_any_element(),
                )
            });

        // ---- cache ----
        let mut cache = Section::new("Storage").keywords("cache clear");
        for (kind, size) in sizes {
            let word = if size.rows == 1 { "item" } else { "items" };
            cache = cache.row(
                theme,
                cache_label(kind),
                &format!("{} {word} · {}", size.rows, human_bytes(size.bytes)),
                btn_ghost(theme, "Clear")
                    .id(ElementId::from(SharedString::from(format!(
                        "cache-{kind:?}"
                    ))))
                    .on_click(cx.listener(move |this, _, _, cx| this.clear_cache(kind, cx)))
                    .into_any_element(),
            );
        }

        // ---- cache lifetimes (SET-CAC-01) ----
        type Field = fn(&mut CacheTtls) -> &mut i64;
        let ttl_rows: [(&'static str, &'static str, &'static str, i64, Field); 7] = [
            (
                "ttl-meta-airing",
                "Anime info, airing",
                "Episodes, dates and scores of anime that are still airing.",
                s.cache.metadata_airing_secs,
                |c| &mut c.metadata_airing_secs,
            ),
            (
                "ttl-meta-finished",
                "Anime info, finished",
                "The same for anime that finished airing; it rarely changes.",
                s.cache.metadata_finished_secs,
                |c| &mut c.metadata_finished_secs,
            ),
            (
                "ttl-schedule",
                "Airing schedule",
                "Air times on Home and the Schedule page.",
                s.cache.schedule_secs,
                |c| &mut c.schedule_secs,
            ),
            (
                "ttl-search",
                "Search and seasons",
                "AniList search results and season charts.",
                s.cache.search_secs,
                |c| &mut c.search_secs,
            ),
            (
                "ttl-mapping",
                "Episode titles",
                "Episode titles and stills from AniZip.",
                s.cache.mapping_secs,
                |c| &mut c.mapping_secs,
            ),
            (
                "ttl-mapping-airing",
                "Episode titles, airing",
                "The same for airing anime, whose new episodes get titles after they air.",
                s.cache.mapping_airing_secs,
                |c| &mut c.mapping_airing_secs,
            ),
            (
                "ttl-images",
                "Images",
                "Posters, banners and episode stills.",
                s.cache.images_secs,
                |c| &mut c.images_secs,
            ),
        ];
        let mut lifetimes = Section::new("Cache lifetimes")
            .keywords("cache ttl refresh lifetime stale expire")
            .description(
                "How long downloaded data counts as fresh. Older data is still shown, and \
                 Seiton refreshes it in the background when online.",
            );
        for (key, label, help, current, field) in ttl_rows {
            let select = self.ttl_select(theme, key, current, field, cx);
            lifetimes = lifetimes.row(theme, label, help, select);
        }

        // ---- history ----
        let history = Section::new("History").row(
            theme,
            "History size",
            "Older history items are deleted beyond this number. Your list is not affected.",
            self.history_limit_select(theme, s.history.limit, cx),
        );

        let torrent_caches = self.settings_torrent_caches(theme, cx);
        vec![network, cache, lifetimes, torrent_caches, history]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ttl_labels_read_as_durations() {
        let labels: Vec<String> = TTL_CHOICES.iter().map(|v| ttl_label(*v)).collect();
        assert_eq!(
            labels,
            [
                "1 hour", "6 hours", "1 day", "3 days", "7 days", "14 days", "30 days"
            ]
        );
        // Values edited by hand in settings.json still read sensibly.
        assert_eq!(ttl_label(90 * 60), "90 minutes");
        assert_eq!(ttl_label(36 * HOUR_SECS), "36 hours");
        // Every default lifetime is one of the choices, so the select shows it checked.
        let d = CacheTtls::default();
        for v in [
            d.metadata_airing_secs,
            d.metadata_finished_secs,
            d.schedule_secs,
            d.search_secs,
            d.mapping_secs,
            d.mapping_airing_secs,
            d.images_secs,
        ] {
            assert!(TTL_CHOICES.contains(&v), "{v}");
        }
    }
}
