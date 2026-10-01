//! Settings sections beyond account/sync/application: library folders (SET-LIB-01),
//! recognition and update triggers (SET-REC-01..03), mpv (SET-MPV-01), cache (SET-CAC-01) and
//! proxy (SET-ADV-01).

use gpui::{
    AnyElement, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, PathPromptOptions, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_store::settings::{EpisodeAhead, ProxyKind};
use seiton_store::{CacheKind, Settings};
use seiton_ui::badge::notice_chip;
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::icons::Icon;
use seiton_ui::input::text_input;
use seiton_ui::menu::{float, popover_card, select_row, select_trigger};
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use super::section_title;
use super::settings::{setting_row, settings_card};
use crate::shell::Shell;

/// Text fields of the extra sections.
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
            super::text_field(window, cx, p)
        };
        let pass = {
            let placeholder = "Password";
            cx.new_input(window, placeholder, true)
        };
        Self {
            poll: field("3", window, cx),
            delay: field("120", window, cx),
            percent: field("80", window, cx),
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
            s.recognition.update_delay_secs.to_string(),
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
    fn small_field(&self, theme: &Theme, input: &Entity<InputState>, width: f32) -> Div {
        div().w(px(width)).child(text_input(theme, input))
    }

    fn update_settings(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Settings)) {
        self.state.update(cx, |s, cx| {
            f(&mut s.settings);
            s.save_settings();
            cx.notify();
        });
    }

    fn add_library_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Add library folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.state.update(cx, |s, _| s.library = None);
                this.update_settings(cx, |s| {
                    for p in paths {
                        // LIBR-01: dedupe case-insensitively.
                        let key = p.to_string_lossy().to_lowercase();
                        if !s
                            .library
                            .folders
                            .iter()
                            .any(|f| f.to_string_lossy().to_lowercase() == key)
                        {
                            s.library.folders.push(p);
                        }
                    }
                });
            });
        })
        .detach();
    }

    fn save_recognition(&mut self, cx: &mut Context<Self>) {
        let f = &self.pages.settings.more;
        let read =
            |e: &Entity<InputState>, cx: &Context<Self>| e.read(cx).value().trim().to_string();
        let (poll, delay, percent) = (read(&f.poll, cx), read(&f.delay, cx), read(&f.percent, cx));
        let parse =
            |s: &str, lo: u32, hi: u32| s.parse::<u32>().ok().filter(|v| (lo..=hi).contains(v));
        match (
            parse(&poll, 1, 60),
            parse(&delay, 0, 3600),
            parse(&percent, 1, 100),
        ) {
            (Some(p), Some(d), Some(pc)) => {
                self.pages.settings.more.error = None;
                self.update_settings(cx, |s| {
                    s.recognition.poll_interval_secs = p;
                    s.recognition.update_delay_secs = d;
                    s.recognition.percent_threshold = pc as u8;
                });
                self.state
                    .update(cx, |s, _| s.flash("Recognition settings saved.", false));
            }
            _ => {
                self.pages.settings.more.error =
                    Some("Poll interval must be 1-60 s, delay 0-3600 s and percent 1-100.".into());
                cx.notify();
            }
        }
    }

    fn save_mpv(&mut self, cx: &mut Context<Self>) {
        let f = &self.pages.settings.more;
        let path = f.mpv_path.read(cx).value().trim().to_string();
        let ipc = f.mpv_ipc.read(cx).value().trim().to_string();
        let args = f.mpv_args.read(cx).value().to_string();
        self.update_settings(cx, |s| {
            s.mpv.path = (!path.is_empty()).then(|| path.into());
            s.mpv.ipc_name = if ipc.is_empty() {
                "seiton-mpv".into()
            } else {
                ipc
            };
            s.mpv.extra_args = args.split_whitespace().map(str::to_owned).collect();
        });
        self.state
            .update(cx, |s, _| s.flash("mpv settings saved.", false));
    }

    /// DET-18: add input-ipc-server to mpv.conf (backup first) so mpv started elsewhere is seen.
    fn add_to_mpv_conf(&mut self, cx: &mut Context<Self>) {
        let (exe, name) = {
            let m = &self.state.read(cx).settings.mpv;
            (m.path.clone(), m.ipc_name.clone())
        };
        let msg = match seiton_player::launch::config_path(exe.as_deref()) {
            None => ("Could not find the mpv config folder.".to_string(), true),
            Some(path) => match seiton_player::launch::ensure_ipc_server(&path, &name) {
                Ok(seiton_player::ConfResult::AlreadyConfigured) => (
                    format!("{} already has input-ipc-server.", path.display()),
                    false,
                ),
                Ok(seiton_player::ConfResult::Added { backup }) => (
                    match backup {
                        Some(b) => format!(
                            "Added input-ipc-server to {} (backup: {}).",
                            path.display(),
                            b.display()
                        ),
                        None => format!("Created {} with input-ipc-server.", path.display()),
                    },
                    false,
                ),
                Err(e) => (format!("Could not edit {}: {e}", path.display()), true),
            },
        };
        self.state.update(cx, |s, cx| {
            s.flash(msg.0, msg.1);
            cx.notify();
        });
    }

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

    fn toggle_setting(
        &mut self,
        theme: &Theme,
        key: &'static str,
        on: bool,
        set: fn(&mut Settings, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        seiton_ui::toggle::toggle_switch(theme, key, on)
            .id(ElementId::from(SharedString::from(format!("{key}-switch"))))
            .on_click(cx.listener(move |this, _, _, cx| this.update_settings(cx, |s| set(s, !on))))
            .into_any_element()
    }

    fn choice<T: Copy + PartialEq + 'static>(
        &mut self,
        theme: &Theme,
        key: &'static str,
        options: &[(T, &'static str)],
        current: T,
        set: fn(&mut Settings, T),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.select_open == Some(key);
        let label = options
            .iter()
            .find(|(v, _)| *v == current)
            .map_or("", |(_, l)| l);
        let options = options.to_vec();
        div()
            .relative()
            .w(px(170.0))
            .child(
                select_trigger(theme, label, open)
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
                    .children(options.into_iter().map(|(v, l)| {
                        select_row(theme, l, v == current)
                            .id(ElementId::from(SharedString::from(format!("{key}-{l}"))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_open = None;
                                this.update_settings(cx, |s| set(s, v));
                            }))
                    }));
                el.child(float((key, 0usize), card, 34.0))
            })
            .into_any_element()
    }

    pub(crate) fn settings_more(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let s = self.state.read(cx).settings.clone();
        let offline = self.state.read(cx).connectivity == seiton_sync::Connectivity::Offline;
        let sizes = self
            .state
            .read(cx)
            .services
            .store
            .cache_sizes()
            .unwrap_or_default();
        let error = self.pages.settings.more.error.clone();

        // ---- library ----
        let mut library = settings_card(theme);
        if s.library.folders.is_empty() {
            library = library.child(
                div()
                    .px(px(16.0))
                    .py(px(12.0))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child("No folders yet. Seiton finds and plays episodes from these folders."),
            );
        }
        for (i, f) in s.library.folders.iter().enumerate() {
            let missing = !f.exists();
            library = library.child(setting_row(
                theme,
                &f.display().to_string(),
                if missing {
                    "Not available right now (unmounted?)"
                } else {
                    ""
                },
                icon_button(theme, Icon::Trash, true)
                    .id(ElementId::from(SharedString::from(format!(
                        "lib-remove-{i}"
                    ))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_settings(cx, |s| {
                            if i < s.library.folders.len() {
                                s.library.folders.remove(i);
                            }
                        })
                    }))
                    .into_any_element(),
            ));
        }
        library = library.child(
            div()
                .px(px(16.0))
                .py(px(10.0))
                .flex()
                .flex_row()
                .justify_end()
                .gap(px(8.0))
                .when(!s.library.folders.is_empty(), |el| {
                    el.child(
                        btn_ghost(theme, "Scan now")
                            .id("lib-scan")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.rebuild_library(cx))
                            })),
                    )
                })
                .child(
                    btn_ghost(theme, "Add folder...")
                        .id("lib-add")
                        .on_click(cx.listener(|this, _, _, cx| this.add_library_folder(cx))),
                ),
        );

        // ---- recognition ----
        let f = &self.pages.settings.more;
        let (poll, delay, percent) = (f.poll.clone(), f.delay.clone(), f.percent.clone());
        let recognition = settings_card(theme)
            .child(setting_row(
                theme,
                "Detect media playing in mpv",
                "Seiton recognizes episodes you play in mpv and updates your list.",
                self.toggle_setting(
                    theme,
                    "rec-enabled",
                    s.recognition.detection_enabled,
                    |s, v| s.recognition.detection_enabled = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Check for mpv every (seconds)",
                "How often Seiton looks for a running mpv, 1-60.",
                self.small_field(theme, &poll, 90.0).into_any_element(),
            ))
            .child(setting_row(
                theme,
                "Update after (seconds)",
                "Countdown before the list is updated; 0 updates at once.",
                self.small_field(theme, &delay, 90.0).into_any_element(),
            ))
            .child(setting_row(
                theme,
                "Or after watching (percent)",
                "Update once this much of the episode was watched.",
                self.small_field(theme, &percent, 90.0).into_any_element(),
            ))
            .child(setting_row(
                theme,
                "Wait for mpv to close",
                "Update only after the player is closed.",
                self.toggle_setting(
                    theme,
                    "rec-wait-close",
                    s.recognition.wait_for_close,
                    |s, v| s.recognition.wait_for_close = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Pause the countdown while paused",
                "Stop counting down while playback is paused.",
                self.toggle_setting(
                    theme,
                    "rec-pause",
                    s.recognition.pause_countdown_while_paused,
                    |s, v| s.recognition.pause_countdown_while_paused = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Ask before updating",
                "Show Update / Cancel instead of updating automatically.",
                self.toggle_setting(
                    theme,
                    "rec-confirm",
                    s.recognition.ask_confirmation,
                    |s, v| s.recognition.ask_confirmation = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Ignore files outside library folders",
                "Only update for files inside your library folders.",
                self.toggle_setting(
                    theme,
                    "rec-library-only",
                    s.recognition.ignore_outside_library,
                    |s, v| s.recognition.ignore_outside_library = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Episode ahead of the next one",
                "When the playing episode skips ahead of your progress.",
                self.choice(
                    theme,
                    "rec-ahead",
                    &[
                        (EpisodeAhead::Confirm, "Ask to confirm"),
                        (EpisodeAhead::Allow, "Update anyway"),
                        (EpisodeAhead::Ignore, "Ignore"),
                    ],
                    s.recognition.episode_ahead,
                    |s, v| s.recognition.episode_ahead = v,
                    cx,
                ),
            ))
            .child(
                div()
                    .px(px(16.0))
                    .py(px(10.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .child(
                        btn_ghost(theme, "Save numbers")
                            .id("rec-save")
                            .on_click(cx.listener(|this, _, _, cx| this.save_recognition(cx))),
                    ),
            );

        // ---- mpv ----
        let f = &self.pages.settings.more;
        let (mpv_path, mpv_ipc, mpv_args) =
            (f.mpv_path.clone(), f.mpv_ipc.clone(), f.mpv_args.clone());
        let mpv = settings_card(theme)
            .child(setting_row(
                theme,
                "mpv executable",
                "Leave empty to use mpv from PATH.",
                self.small_field(theme, &mpv_path, 300.0).into_any_element(),
            ))
            .child(setting_row(
                theme,
                "IPC name",
                "Pipe (Windows) or socket name Seiton connects to.",
                self.small_field(theme, &mpv_ipc, 200.0).into_any_element(),
            ))
            .child(setting_row(
                theme,
                "Extra arguments",
                "Passed to mpv when Seiton starts playback.",
                self.small_field(theme, &mpv_args, 300.0).into_any_element(),
            ))
            .child(
                div()
                    .px(px(16.0))
                    .py(px(10.0))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        btn_ghost(theme, "Add to mpv.conf")
                            .id("mpv-conf")
                            .on_click(cx.listener(|this, _, _, cx| this.add_to_mpv_conf(cx))),
                    )
                    .child(
                        btn_ghost(theme, "Save mpv settings")
                            .id("mpv-save")
                            .on_click(cx.listener(|this, _, _, cx| this.save_mpv(cx))),
                    ),
            );

        // ---- cache ----
        let mut cache = settings_card(theme).child(setting_row(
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
        ));
        for (kind, size) in sizes {
            cache = cache.child(setting_row(
                theme,
                cache_label(kind),
                &format!("{} items · {}", size.rows, human_bytes(size.bytes)),
                btn_ghost(theme, "Clear")
                    .id(ElementId::from(SharedString::from(format!(
                        "cache-{kind:?}"
                    ))))
                    .on_click(cx.listener(move |this, _, _, cx| this.clear_cache(kind, cx)))
                    .into_any_element(),
            ));
        }

        // ---- proxy ----
        let f = &self.pages.settings.more;
        let (host, port, user, pass) = (
            f.proxy_host.clone(),
            f.proxy_port.clone(),
            f.proxy_user.clone(),
            f.proxy_pass.clone(),
        );
        let proxy = settings_card(theme)
            .child(setting_row(
                theme,
                "Proxy type",
                "Used for AniList, AniZip and images.",
                self.choice(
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
                ),
            ))
            .when(s.proxy.kind != ProxyKind::None, |el| {
                el.child(setting_row(
                    theme,
                    "Server",
                    "Host and port.",
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(self.small_field(theme, &host, 200.0))
                        .child(self.small_field(theme, &port, 80.0))
                        .into_any_element(),
                ))
                .child(setting_row(
                    theme,
                    "Authentication",
                    "Optional.",
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(self.small_field(theme, &user, 140.0))
                        .child(self.small_field(theme, &pass, 140.0))
                        .into_any_element(),
                ))
                .child(
                    div()
                        .px(px(16.0))
                        .py(px(10.0))
                        .flex()
                        .flex_row()
                        .justify_end()
                        .child(
                            btn_ghost(theme, "Save proxy")
                                .id("proxy-save")
                                .on_click(cx.listener(|this, _, _, cx| this.save_proxy(cx))),
                        ),
                )
            });

        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(section_title(theme, "Library"))
            .child(library)
            .child(section_title(theme, "Recognition"));
        if let Some(e) = error {
            body = body.child(notice_chip(theme, false, e));
        }
        body.child(recognition)
            .child(section_title(theme, "mpv"))
            .child(mpv)
            .child(section_title(theme, "Cache"))
            .child(cache)
            .child(section_title(theme, "Network"))
            .child(proxy)
            .child(self.settings_shortcuts(theme, cx))
            .child(section_title(theme, "About"))
            .child(self.about_section(theme, cx))
    }
}
