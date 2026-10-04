//! Settings > Network & Storage: connection state and the proxy (SET-ADV-01), cache sizes with
//! Clear (SET-CAC-01) and the history size (HIST-04). Also holds the text fields of the
//! Library and Playback pages ([`MoreForm`]).

use gpui::{
    AnyElement, Context, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_store::settings::ProxyKind;
use seiton_store::{CacheKind, Settings};
use seiton_ui::badge::notice_chip;
use seiton_ui::button::btn_ghost;
use seiton_ui::input::text_input;
use seiton_ui::menu::{float, popover_card, select_row, select_trigger};
use seiton_ui::theme::Theme;

use super::kit::{Section, card_actions};
use crate::shell::Shell;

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
    pub error: Option<String>,
}

impl MoreForm {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let field = |p: &str, window: &mut Window, cx: &mut Context<Shell>| {
            crate::pages::text_field(window, cx, p)
        };
        let pass = {
            let placeholder = "Password";
            cx.new_input(window, placeholder, true)
        };
        Self {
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
            error: None,
        }
    }

    /// Load the current values into the fields.
    pub fn sync_from(&self, s: &Settings, window: &mut Window, cx: &mut Context<Shell>) {
        let set =
            |e: &Entity<InputState>, v: String, window: &mut Window, cx: &mut Context<Shell>| {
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

impl NewInput for Context<'_, Shell> {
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

impl Shell {
    fn save_proxy(&mut self, cx: &mut Context<Self>) {
        let f = &self.pages.settings.more;
        let host = f.proxy_host.read(cx).value().trim().to_string();
        let port_text = f.proxy_port.read(cx).value().trim().to_string();
        let user = f.proxy_user.read(cx).value().trim().to_string();
        let pass = f.proxy_pass.read(cx).value().to_string();
        let port = if port_text.is_empty() {
            Some(0)
        } else {
            port_text.parse::<u16>().ok()
        };
        let Some(port) = port else {
            self.pages.settings.more.error = Some("The proxy port must be a number.".into());
            cx.notify();
            return;
        };
        self.pages.settings.more.error = None;
        self.update_settings(cx, |s| {
            s.proxy.host = host;
            s.proxy.port = port;
            s.proxy.username = user;
            s.proxy.password = pass;
        });
        self.state.update(cx, |s, _| {
            s.flash("Proxy saved; it applies after restarting Seiton.", false)
        });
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
                    }
                    s.data_version += 1;
                    s.flash(format!("{} cleared.", cache_label(kind)), false);
                }
                Err(e) => s.flash(format!("Could not clear: {e}"), true),
            }
            cx.notify();
        });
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
                            }))
                    }));
                el.child(float(
                    "history-limit-menu",
                    card,
                    34.0,
                    Shell::dismiss_select(cx),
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
        let sizes = self
            .state
            .read(cx)
            .services
            .store
            .cache_sizes()
            .unwrap_or_default();
        let f = &self.pages.settings.more;
        let error = f.error.clone();
        let (host, port, user, pass) = (
            f.proxy_host.clone(),
            f.proxy_port.clone(),
            f.proxy_user.clone(),
            f.proxy_pass.clone(),
        );
        let field = |e: &Entity<InputState>, w: f32| div().w(px(w)).child(text_input(theme, e));

        // ---- proxy ----
        let kind = self.choice(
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
            .when_some(error, |s, e| s.notice(notice_chip(theme, false, e)))
            .row(
                theme,
                "Connection",
                "Everything works offline; caches are refreshed when online.",
                div()
                    .text_color(if offline {
                        theme.warning
                    } else {
                        theme.text_muted
                    })
                    .child(if offline { "Offline" } else { "Online" })
                    .into_any_element(),
            )
            .row(
                theme,
                "Proxy type",
                "Used for AniList, AniZip and images.",
                kind,
            )
            .when(s.proxy.kind != ProxyKind::None, |sec| {
                sec.row(
                    theme,
                    "Proxy server",
                    "Host and port.",
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(field(&host, 200.0))
                        .child(field(&port, 80.0))
                        .into_any_element(),
                )
                .row(
                    theme,
                    "Proxy authentication",
                    "Optional.",
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(field(&user, 140.0))
                        .child(field(&pass, 140.0))
                        .into_any_element(),
                )
                .child(
                    card_actions().child(
                        btn_ghost(theme, "Save proxy")
                            .id("proxy-save")
                            .on_click(cx.listener(|this, _, _, cx| this.save_proxy(cx))),
                    ),
                )
            });

        // ---- cache ----
        let mut cache = Section::new("Cache").keywords("clear storage");
        for (kind, size) in sizes {
            cache = cache.row(
                theme,
                cache_label(kind),
                &format!("{} items · {}", size.rows, human_bytes(size.bytes)),
                btn_ghost(theme, "Clear")
                    .id(ElementId::from(SharedString::from(format!(
                        "cache-{kind:?}"
                    ))))
                    .on_click(cx.listener(move |this, _, _, cx| this.clear_cache(kind, cx)))
                    .into_any_element(),
            );
        }

        // ---- history ----
        let history = Section::new("History").row(
            theme,
            "History size",
            "Older history items are deleted beyond this number. Your list is not affected.",
            self.history_limit_select(theme, s.history.limit, cx),
        );

        vec![network, cache, history]
    }
}
