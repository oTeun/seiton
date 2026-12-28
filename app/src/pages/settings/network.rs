//! Settings > Network & Storage: connection state and the proxy (SET-ADV-01), Clear cache
//! (SET-CAC-01) and the history size (HIST-04). Also holds the text fields of the Playback page
//! ([`MoreForm`]).

use gpui::{
    AnyElement, AppContext as _, Context, ElementId, Entity, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_store::Settings;
use seiton_store::settings::{ProxyKind, ProxySettings};
use seiton_ui::button::btn_ghost;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{float, popover_card, select_row, select_trigger};
use seiton_ui::theme::{Theme, ink, layout};
use seiton_ui::typography::ui_size;

use super::SettingsView;
use super::kit::Section;
use super::proxy::{ProxyEdit, ProxyForm};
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
    pub percent: Entity<InputState>,
    pub mpv_path: Entity<InputState>,
    pub mpv_ipc: Entity<InputState>,
    pub mpv_args: Entity<InputState>,
    pub proxy: ProxyForm,
    /// Size of the caches, read when Settings opens and after a clear (#125).
    pub cache_bytes: u64,
}

impl MoreForm {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let field = |p: &str, window: &mut Window, cx: &mut Context<SettingsView>| {
            crate::pages::text_field(window, cx, p)
        };
        let f = Self {
            percent: field("85", window, cx),
            mpv_path: field("Auto-detect", window, cx),
            mpv_ipc: field("seiton-mpv", window, cx),
            mpv_args: field("--fs --volume=80", window, cx),
            proxy: ProxyForm::new(window, cx, SettingsView::edit_proxy),
            cache_bytes: 0,
        };
        bind(
            window,
            cx,
            "Update after watching",
            &f.percent,
            |t: &str| validate::number(t, 1, 100),
            |this, v, _, cx| {
                this.update_settings(cx, |s| s.recognition.percent_threshold = v as u8)
            },
        );
        bind(
            window,
            cx,
            "mpv executable",
            &f.mpv_path,
            validate::optional_file,
            |this, v, _, cx| {
                this.update_settings(cx, |s| s.mpv.path = (!v.is_empty()).then(|| v.into()))
            },
        );
        bind(
            window,
            cx,
            "IPC name",
            &f.mpv_ipc,
            validate::trimmed,
            |this, v, _, cx| {
                this.update_settings(cx, |s| {
                    s.mpv.ipc_name = if v.is_empty() { "seiton-mpv".into() } else { v }
                })
            },
        );
        bind(
            window,
            cx,
            "Extra arguments",
            &f.mpv_args,
            validate::raw,
            |this, v, _, cx| {
                this.update_settings(cx, |s| {
                    s.mpv.extra_args = v.split_whitespace().map(str::to_owned).collect()
                })
            },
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
        let p = &s.proxy;
        let values = (&*p.host, p.port, &*p.username, &*p.password);
        self.proxy.set(values, window, cx);
    }
}

impl SettingsView {
    /// Change the proxy. All but the built-in torrent client, when that has no choice of its own,
    /// read it at startup, so say so when it changed.
    fn update_proxy(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut ProxySettings)) {
        let before = self.state.read(cx).settings.proxy.clone();
        self.update_settings(cx, |s| f(&mut s.proxy));
        if self.state.read(cx).settings.proxy != before {
            self.state.update(cx, |s, _| {
                s.flash("Proxy saved; it applies after restarting Seiton.", false)
            });
        }
    }

    /// The settings in memory keep the password, for the field and for logging in again during
    /// this run.
    fn edit_proxy(&mut self, edit: ProxyEdit, cx: &mut Context<Self>) {
        match edit {
            ProxyEdit::Host(v) => self.update_proxy(cx, |p| p.host = v),
            ProxyEdit::Port(v) => self.update_proxy(cx, |p| p.port = v),
            ProxyEdit::Username(v) => self.update_proxy(cx, |p| p.username = v),
            ProxyEdit::Password(v) => {
                if self.state.read(cx).settings.proxy.password != v
                    && self.save_proxy_password(crate::services::PROXY_SECRET, &v, cx)
                {
                    self.update_proxy(cx, |p| {
                        p.password = v;
                        // Stored: a copy an older version left in settings.json can go.
                        p.legacy_password.clear();
                    });
                }
            }
        }
    }

    /// Clear every cache (DATA-07). The history, queued edits and stored `.torrent`
    /// files are not caches: they stay.
    fn clear_cache(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            match s.services.store.clear_caches() {
                Ok(files) => {
                    for f in files {
                        let _ = std::fs::remove_file(f);
                    }
                    s.services.torrents.clear_cache();
                    s.posters.clear(cx);
                    s.stills.clear(cx);
                    s.thumbs.clear();
                    s.off_list.clear();
                    s.titles_version += 1;
                    s.reload_airing();
                    s.data_version += 1;
                    s.flash("Cache cleared.", false);
                }
                Err(e) => s.flash(format!("Could not clear the cache: {e}"), true),
            }
            cx.notify();
        });
        self.load_cache_size(cx);
    }

    /// Read the size of the caches off the UI thread.
    pub(crate) fn load_cache_size(&mut self, cx: &mut Context<Self>) {
        let services = &self.state.read(cx).services;
        let (store, torrents) = (services.store.clone(), services.torrents.clone());
        let read = cx.background_spawn(async move {
            store.cache_bytes().or_log("the cache size") + torrents.cache_bytes()
        });
        cx.spawn(async move |this, cx| {
            let bytes = read.await;
            let _ = this.update(cx, |this, cx| {
                this.form.more.cache_bytes = bytes;
                cx.notify();
            });
        })
        .detach();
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
                    layout::CONTROL_H + 4.0,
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
            .row(theme, "Proxy", "Applies after restarting Seiton.", kind)
            .found_by("socks5 http")
            .when(s.proxy.kind != ProxyKind::None, |sec| {
                self.proxy_rows(sec, theme, &self.form.more.proxy)
            });

        // ---- cache ----
        let cache = Section::new("Storage").row(
            theme,
            "Clear cache",
            &seiton_core::stats::format_bytes(self.form.more.cache_bytes),
            btn_ghost(theme, "Clear")
                .id("cache-clear")
                .on_click(cx.listener(|this, _, _, cx| this.clear_cache(cx)))
                .into_any_element(),
        );

        // ---- history ----
        let history = Section::new("History").row(
            theme,
            "History size",
            "Older entries are removed; your anime list is not affected.",
            self.history_limit_select(theme, s.history.limit, cx),
        );

        vec![network, cache, history]
    }
}
