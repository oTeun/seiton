//! Settings > Account & Sync (SET-ACC-*, SYNC-02): browser login, token paste, a public
//! username for read-only use, and the synchronization switches.

use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_anilist::auth::{CLIENT_ID, client_secret};
use seiton_anilist::{
    AccessToken, AuthError, Callback, Grant, HttpConfig, LoopbackConfig, LoopbackServer,
    authorize_url, exchange_code, parse_pasted_token,
};
use seiton_sync::AuthState;
use seiton_ui::badge::notice_chip;
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::input::text_input;
use seiton_ui::theme::Theme;

use super::kit::Section;
use crate::shell::Shell;
use crate::state::AppState;

/// SET-ACC-01: AniList's sign-up page.
const SIGNUP_URL: &str = "https://anilist.co/signup";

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

    /// SYNC-02: loopback redirect login with Seiton's AniList client.
    fn login_in_browser(&mut self, cx: &mut Context<Self>) {
        let http = HttpConfig {
            proxy: crate::services::proxy_config(&self.state.read(cx).settings.proxy),
            ..HttpConfig::default()
        };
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
            let grant = Grant::for_build();
            let url = authorize_url(CLIENT_ID, &server.redirect_uri(), grant);
            let Ok(wait) = this.update(cx, |_, cx| {
                cx.open_url(&url);
                gpui_tokio::Tokio::spawn(cx, async move {
                    match server
                        .wait_for_callback(Duration::from_secs(300), AppState::now)
                        .await?
                    {
                        Callback::Token(token) => Ok(token),
                        Callback::Code(code) => {
                            let secret = client_secret().ok_or(AuthError::NoToken)?;
                            let http = http
                                .build_client()
                                .map_err(|e| AuthError::Exchange(e.to_string()))?;
                            exchange_code(&http, secret, &code, AppState::now()).await
                        }
                    }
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

    pub(super) fn settings_account(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        let state = self.state.read(cx);
        let settings = state.settings.clone();
        let auth = state.auth.clone();
        let viewer = state.viewer.clone();
        let form = &self.pages.settings;
        let (busy, error) = (form.login_busy, form.login_error.clone());
        let (username, token) = (form.username.clone(), form.token.clone());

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

        let account = Section::new("AniList account")
            .keywords("login log in logout sign up")
            .row(
                theme,
                "AniList account",
                "Edits sync to AniList; everything also works offline.",
                account_status,
            )
            .row(
                theme,
                "Access token",
                "Alternative to the browser login: paste an AniList access token.",
                field(&token, use_token),
            )
            .row(
                theme,
                "Public list",
                "Without logging in, read this user's public list (read-only).",
                field(&username, save_user),
            )
            .when_some(error.or(expired_hint), |s, e| {
                s.child(div().p(px(12.0)).child(notice_chip(theme, false, e)))
            });

        // ---- sync ----
        let sync = Section::new("Synchronization")
            .row(
                theme,
                "Synchronize automatically",
                "Send changes to AniList as soon as possible.",
                self.setting_toggle(
                    theme,
                    "sync-enabled",
                    settings.account.sync_enabled,
                    |s, v| s.account.sync_enabled = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Synchronize at startup",
                "Download your list when Seiton starts.",
                self.setting_toggle(
                    theme,
                    "sync-startup",
                    settings.account.sync_at_startup,
                    |s, v| s.account.sync_at_startup = v,
                    cx,
                ),
            );
        vec![account, sync]
    }
}
