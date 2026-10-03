//! Settings page (SET-*): account (loopback login / token paste / public username), sync,
//! application. Later sections (library, recognition, mpv, cache, proxy) are added with the
//! Settings step of M3.

use seiton_ui::typography::ui_size;
use std::time::Duration;

use gpui::{
    AnyElement, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_anilist::{
    AccessToken, LoopbackConfig, LoopbackServer, authorize_url, parse_pasted_token,
};
use seiton_core::TitleLanguage;
use seiton_sync::AuthState;
use seiton_ui::badge::notice_chip;
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::input::text_input;
use seiton_ui::menu::{float, popover_card, select_row, select_trigger};
use seiton_ui::theme::{Theme, hairline, layout};
use seiton_ui::toggle::toggle_switch;

use super::{section_title, text_field};
use crate::shell::Shell;
use crate::state::AppState;

/// Text fields of the settings page and login progress.
pub struct SettingsForm {
    pub username: Entity<InputState>,
    pub client_id: Entity<InputState>,
    pub token: Entity<InputState>,
    pub login_busy: bool,
    pub login_error: Option<String>,
    pub more: super::settings_more::MoreForm,
}

impl SettingsForm {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let token = text_field(window, cx, "Paste an access token or the redirect URL");
        Self {
            username: text_field(window, cx, "AniList username"),
            client_id: text_field(window, cx, "Client ID from anilist.co/settings/developer"),
            token,
            login_busy: false,
            login_error: None,
            more: super::settings_more::MoreForm::new(window, cx),
        }
    }

    /// Load the current values into the fields.
    pub fn sync_from(
        &self,
        user: String,
        client: String,
        window: &mut Window,
        cx: &mut Context<Shell>,
    ) {
        self.username
            .update(cx, |i, cx| i.set_value(user, window, cx));
        self.client_id
            .update(cx, |i, cx| i.set_value(client, window, cx));
    }
}

/// A settings row: title and hint on the left, control on the right.
/// SET-ACC-01: AniList's sign-up page.
const SIGNUP_URL: &str = "https://anilist.co/signup";

pub(crate) fn setting_row(theme: &Theme, title: &str, hint: &str, control: AnyElement) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .px(px(16.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(hairline(0.06))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_BODY))
                        .child(SharedString::from(title.to_string())),
                )
                // An empty hint adds no line, so one-line rows centre their title.
                .when(!hint.is_empty(), |el| {
                    el.child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_muted)
                            .child(SharedString::from(hint.to_string())),
                    )
                }),
        )
        .child(control)
}

pub(crate) fn settings_card(theme: &Theme) -> Div {
    div()
        .max_w(px(720.0))
        .rounded(px(layout::PANEL_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_card)
}

impl Shell {
    fn save_token_and_login(&mut self, token: AccessToken, cx: &mut Context<Self>) {
        let sync = self.state.read(cx).services.sync.clone();
        self.pages.settings.login_busy = true;
        self.pages.settings.login_error = None;
        let stored = seiton_platform::secrets::StoredToken {
            token: token.token.clone(),
            expires_at: token.expires_at,
        };
        let task = gpui_tokio::Tokio::spawn(cx, async move { sync.login(token).await });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.pages.settings.login_busy = false;
                match result {
                    Ok(Ok(v)) => {
                        if let Err(e) = seiton_platform::secrets::save_token(&stored) {
                            this.pages.settings.login_error =
                                Some(format!("Logged in, but the token could not be stored: {e}"));
                        }
                        this.state.update(cx, |s, cx| {
                            s.viewer = Some(v.clone());
                            s.auth = AuthState::LoggedIn;
                            s.flash(format!("Logged in as {}", v.name), false);
                            cx.notify();
                        });
                    }
                    Ok(Err(e)) => this.pages.settings.login_error = Some(e.to_string()),
                    Err(e) => this.pages.settings.login_error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// SYNC-02: loopback redirect login.
    fn login_in_browser(&mut self, cx: &mut Context<Self>) {
        let client_id = self
            .state
            .read(cx)
            .settings
            .account
            .client_id
            .trim()
            .to_string();
        if client_id.is_empty() {
            self.pages.settings.login_error =
                Some("Enter your AniList client ID first (see the hint below).".into());
            cx.notify();
            return;
        }
        self.pages.settings.login_busy = true;
        self.pages.settings.login_error = None;
        let bind = gpui_tokio::Tokio::spawn(cx, async move {
            LoopbackServer::bind(&LoopbackConfig::default()).await
        });
        cx.spawn(async move |this, cx| {
            let server = match bind.await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.pages.settings.login_busy = false;
                        this.pages.settings.login_error = Some(e.to_string());
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let url = authorize_url(&client_id, Some(&server.redirect_uri()));
            let Ok(wait) = this.update(cx, |_, cx| {
                cx.open_url(&url);
                gpui_tokio::Tokio::spawn(cx, async move {
                    server
                        .wait_for_token(Duration::from_secs(300), AppState::now)
                        .await
                })
            }) else {
                return;
            };
            let result = wait.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(token)) => this.save_token_and_login(token, cx),
                Ok(Err(e)) => {
                    this.pages.settings.login_busy = false;
                    this.pages.settings.login_error = Some(e.to_string());
                    cx.notify();
                }
                Err(_) => {}
            });
        })
        .detach();
        cx.notify();
    }

    fn use_pasted_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.pages.settings.token.read(cx).value().to_string();
        match parse_pasted_token(&text, AppState::now()) {
            Ok(token) => {
                self.pages
                    .settings
                    .token
                    .update(cx, |i, cx| i.set_value("", window, cx));
                self.save_token_and_login(token, cx);
            }
            Err(e) => {
                self.pages.settings.login_error = Some(e.to_string());
                cx.notify();
            }
        }
    }

    fn logout(&mut self, cx: &mut Context<Self>) {
        let _ = seiton_platform::secrets::delete_token();
        self.state.update(cx, |s, cx| {
            if let Err(e) = s.services.sync.logout() {
                s.flash(e.to_string(), true);
            }
            s.viewer = None;
            s.auth = AuthState::LoggedOut;
            cx.notify();
        });
    }

    fn toggle(
        &mut self,
        theme: &Theme,
        key: &'static str,
        on: bool,
        set: fn(&mut seiton_store::Settings, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        toggle_switch(theme, key, on)
            .id(ElementId::from(SharedString::from(format!("{key}-switch"))))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |s, cx| {
                    set(&mut s.settings, !on);
                    s.save_settings();
                    cx.notify();
                })
            }))
            .into_any_element()
    }

    pub(crate) fn settings_body(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = self.state.read(cx);
        let settings = state.settings.clone();
        let auth = state.auth.clone();
        let viewer = state.viewer.clone();
        let form = &self.pages.settings;
        let (busy, error) = (form.login_busy, form.login_error.clone());
        let (username, client_id, token) = (
            form.username.clone(),
            form.client_id.clone(),
            form.token.clone(),
        );

        // ---- account ----
        let account_status: AnyElement = match (&auth, &viewer) {
            (AuthState::LoggedIn, Some(v)) => div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(format!("Logged in as {}", v.name))
                .child(
                    btn_ghost(theme, "Log out")
                        .id("logout")
                        .on_click(cx.listener(|this, _, _, cx| this.logout(cx))),
                )
                .into_any_element(),
            _ => div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                // SET-ACC-01: a way to sign up when there is no account yet.
                .child(
                    btn_ghost(theme, "Create an account")
                        .id("signup")
                        .on_click(|_, _, cx| cx.open_url(SIGNUP_URL)),
                )
                .child(
                    btn_primary(
                        theme,
                        if busy {
                            "Waiting for the browser..."
                        } else {
                            "Log in with AniList"
                        },
                    )
                    .id("login")
                    .when(!busy, |el| {
                        el.on_click(cx.listener(|this, _, _, cx| this.login_in_browser(cx)))
                    }),
                )
                .into_any_element(),
        };
        let expired_hint = match &auth {
            AuthState::Expired(m) => Some(m.clone()),
            _ => None,
        };

        let field = |input: &Entity<InputState>, save: AnyElement| {
            div()
                .w(px(360.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(div().flex_1().child(text_input(theme, input)))
                .child(save)
                .into_any_element()
        };
        let save_client = btn_ghost(theme, "Save")
            .id("save-client")
            .on_click(cx.listener(move |this, _, _, cx| {
                let v = this
                    .pages
                    .settings
                    .client_id
                    .read(cx)
                    .value()
                    .trim()
                    .to_string();
                this.state.update(cx, |s, cx| {
                    s.settings.account.client_id = v;
                    s.save_settings();
                    s.flash("Client ID saved.", false);
                    cx.notify();
                });
            }))
            .into_any_element();
        let save_user = btn_ghost(theme, "Save")
            .id("save-user")
            .on_click(cx.listener(move |this, _, _, cx| {
                let v = this
                    .pages
                    .settings
                    .username
                    .read(cx)
                    .value()
                    .trim()
                    .to_string();
                this.state.update(cx, |s, cx| {
                    s.settings.account.username = v;
                    s.save_settings();
                    s.services.sync.synchronize();
                    cx.notify();
                });
            }))
            .into_any_element();
        let use_token = btn_ghost(theme, "Use token")
            .id("use-token")
            .on_click(cx.listener(|this, _, window, cx| this.use_pasted_token(window, cx)))
            .into_any_element();

        let mut account = settings_card(theme)
            .child(setting_row(
                theme,
                "AniList account",
                "Edits sync to AniList; everything also works offline.",
                account_status,
            ))
            .child(setting_row(
                theme,
                "Client ID",
                "Create a client at anilist.co/settings/developer with redirect URL http://127.0.0.1:47653/callback.",
                field(&client_id, save_client),
            ))
            .child(setting_row(
                theme,
                "Access token",
                "Alternative to the browser login: paste the token or the whole redirect URL.",
                field(&token, use_token),
            ))
            .child(setting_row(
                theme,
                "Public list",
                "Without logging in, read this user's public list (read-only).",
                field(&username, save_user),
            ));
        if let Some(e) = error.or(expired_hint) {
            account = account.child(div().p(px(12.0)).child(notice_chip(theme, false, e)));
        }

        // ---- sync ----
        let sync = settings_card(theme)
            .child(setting_row(
                theme,
                "Synchronize automatically",
                "Send changes to AniList as soon as possible.",
                self.toggle(
                    theme,
                    "sync-enabled",
                    settings.account.sync_enabled,
                    |s, v| s.account.sync_enabled = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Synchronize at startup",
                "Download your list when Seiton starts.",
                self.toggle(
                    theme,
                    "sync-startup",
                    settings.account.sync_at_startup,
                    |s, v| s.account.sync_at_startup = v,
                    cx,
                ),
            ));

        // ---- application ----
        let lang = settings.app.title_language;
        let open = self.select_open == Some("title-language");
        let languages = [
            (TitleLanguage::Romaji, "Romaji"),
            (TitleLanguage::English, "English"),
            (TitleLanguage::Native, "Native"),
        ];
        let current = languages
            .iter()
            .find(|(l, _)| *l == lang)
            .map_or("Romaji", |(_, n)| n);
        let language_select = div()
            .relative()
            .w(px(160.0))
            .child(
                select_trigger(theme, current, open)
                    .id("language-select")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.select_open = if this.select_open == Some("title-language") {
                            None
                        } else {
                            Some("title-language")
                        };
                        cx.notify();
                    })),
            )
            .when(open, |el| {
                let card = popover_card(theme)
                    .w(px(160.0))
                    .children(languages.map(|(l, name)| {
                        select_row(theme, name, l == lang)
                            .id(ElementId::from(SharedString::from(format!(
                                "language-{name}"
                            ))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_open = None;
                                this.state.update(cx, |s, cx| {
                                    s.settings.app.title_language = l;
                                    s.save_settings();
                                    s.reload_list();
                                    cx.notify();
                                });
                            }))
                    }));
                el.child(float(
                    "language-menu",
                    card,
                    34.0,
                    Shell::dismiss_select(cx),
                ))
            })
            .into_any_element();
        // SHELL-13: UI language; the catalog switches at once, already-built text on restart.
        let ui_langs = seiton_ui::i18n::available(Some(
            &self.state.read(cx).services.dirs.root().join("locales"),
        ));
        let ui_code = settings.app.language.clone();
        let ui_open = self.select_open == Some("ui-language");
        let ui_current = ui_langs
            .iter()
            .find(|(c, _)| *c == ui_code)
            .map_or_else(|| "English".to_string(), |(_, n)| n.clone());
        let ui_language_select = div()
            .relative()
            .w(px(160.0))
            .child(
                select_trigger(theme, ui_current, ui_open)
                    .id("ui-language-select")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.select_open = if this.select_open == Some("ui-language") {
                            None
                        } else {
                            Some("ui-language")
                        };
                        cx.notify();
                    })),
            )
            .when(ui_open, |el| {
                let card = popover_card(theme)
                    .w(px(160.0))
                    .children(ui_langs.into_iter().map(|(code, name)| {
                        let selected = code == ui_code;
                        select_row(theme, name, selected)
                            .id(ElementId::from(SharedString::from(format!(
                                "ui-language-{code}"
                            ))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_open = None;
                                let code = code.clone();
                                this.state.update(cx, |s, cx| {
                                    let dir = s.services.dirs.root().join("locales");
                                    match seiton_ui::i18n::set_language(&code, Some(&dir)) {
                                        Ok(()) => {
                                            s.settings.app.language = code;
                                            s.save_settings();
                                            s.flash(
                                            seiton_ui::i18n::tr_owned(
                                                "Restart Seiton to apply the language everywhere.",
                                            ),
                                            false,
                                        );
                                        }
                                        Err(e) => s.flash(e, true),
                                    }
                                    cx.notify();
                                });
                                cx.notify();
                            }))
                    }));
                el.child(float(
                    "ui-language-menu",
                    card,
                    34.0,
                    Shell::dismiss_select(cx),
                ))
            })
            .into_any_element();
        let app = settings_card(theme)
            .child(setting_row(
                theme,
                "Language",
                "Language of Seiton's menus and pages. Add catalogs in the data folder's locales folder.",
                ui_language_select,
            ))
            .child(setting_row(
                theme,
                "Title language",
                "How anime titles are displayed.",
                language_select,
            ))
            .child(setting_row(
                theme,
                "Close to tray",
                "Keep running in the tray when the window is closed.",
                self.toggle(
                    theme,
                    "close-tray",
                    settings.app.close_to_tray,
                    |s, v| s.app.close_to_tray = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Minimize to tray",
                "Hide the window in the tray when minimized.",
                self.toggle(
                    theme,
                    "min-tray",
                    settings.app.minimize_to_tray,
                    |s, v| s.app.minimize_to_tray = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Start minimized",
                "Start in the tray.",
                self.toggle(
                    theme,
                    "start-min",
                    settings.app.start_minimized,
                    |s, v| s.app.start_minimized = v,
                    cx,
                ),
            ));

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(section_title(theme, "Account"))
            .child(account)
            .child(section_title(theme, "Synchronization"))
            .child(sync)
            .child(section_title(theme, "Application"))
            .child(app)
            .child(self.settings_appearance(theme, window, cx))
            .child(self.settings_list(theme, cx))
            .child(self.settings_more(theme, cx))
            .child(self.settings_torrents(theme, window, cx))
    }
}
