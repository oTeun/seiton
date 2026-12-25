//! Settings > Account & Sync (SET-ACC-*, SYNC-02): browser login, token paste, a public
//! username for read-only use, and the synchronization switches.

use std::time::Duration;

use gpui::{
    Context, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use seiton_anilist::auth::{CLIENT_ID, client_secret};
use seiton_anilist::{
    AccessToken, AuthError, Callback, Grant, HttpConfig, LoopbackConfig, LoopbackServer,
    authorize_url, exchange_code, parse_pasted_token,
};
use seiton_store::QueueAction;
use seiton_sync::{AuthState, QueuedEdits, SyncError};
use seiton_ui::badge::notice_chip;
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::score::score_text;
use seiton_ui::theme::{Theme, hairline, layout};
use seiton_ui::typography::ui_size;

use super::kit::{ROW_PAD_X, Section};
use super::{SettingsEvent, SettingsView};
use crate::pages::history::describe_patch;
use crate::shell::Confirm;
use crate::state::AppState;

/// SET-ACC-01: AniList's sign-up page.
const SIGNUP_URL: &str = "https://anilist.co/signup";

/// Whose AniList profile the link opens: the logged-in viewer, else the public username.
fn profile_name(viewer: Option<&str>, username: &str) -> Option<String> {
    viewer
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .or_else(|| Some(username.trim()).filter(|n| !n.is_empty()))
        .map(str::to_owned)
}

/// AniList profile page (NAV-11).
fn profile_url(name: &str) -> String {
    format!(
        "https://anilist.co/user/{}/",
        seiton_core::links::url_encode(name)
    )
}

/// Who is logged in and what is still on its way to AniList, for the account card above the
/// page list and the top of Account & Sync.
pub(super) struct SyncSummary {
    pub name: Option<String>,
    pub logged_in: bool,
    pub expired: bool,
    /// Queued changes not (yet) rejected: offline, or simply not sent yet.
    pub waiting: usize,
    /// Queued changes AniList refused while online.
    pub failed: usize,
    pub offline: bool,
}

/// Being offline is normal: while offline every queued change counts as waiting. Online, a
/// queued change with an error from its last attempt counts as failed (the queue keeps only
/// the message, not why it failed).
pub(super) fn sync_summary(state: &AppState) -> SyncSummary {
    let offline = state.connectivity == seiton_sync::Connectivity::Offline;
    let failed = if offline || state.queue_len == 0 {
        0
    } else {
        state
            .queue
            .iter()
            .filter(|i| i.last_error.is_some())
            .count()
    };
    SyncSummary {
        name: state.viewer.as_ref().map(|v| v.name.clone()),
        logged_in: matches!(state.auth, AuthState::LoggedIn),
        expired: matches!(state.auth, AuthState::Expired(_)),
        waiting: state.queue_len.saturating_sub(failed),
        failed,
        offline,
    }
}

/// How many queued changes Account & Sync lists.
const PENDING_SHOWN: usize = 5;

/// The first `limit` queued changes: anime title, what changes, and the last error.
fn pending_changes(state: &AppState, limit: usize) -> Vec<(String, String, Option<String>)> {
    if state.queue_len == 0 {
        return Vec::new();
    }
    let fmt = state.score_format();
    state
        .queue
        .iter()
        .take(limit)
        .map(|q| {
            let title = state
                .row(q.anime_id)
                .map(|r| r.title.to_string())
                .or_else(|| {
                    state
                        .anime(q.anime_id)
                        .map(|a| state.title_of(a).to_string())
                })
                .unwrap_or_else(|| format!("#{}", q.anime_id));
            let what = match q.action {
                QueueAction::Delete => "Remove from list".to_string(),
                QueueAction::Add => format!("Add · {}", describe_patch(&q.patch, fmt)),
                QueueAction::Update => describe_patch(&q.patch, fmt),
            };
            (title, what, q.last_error.clone())
        })
        .collect()
}

impl SyncSummary {
    /// Icon, colour and text of the one-line sync state.
    pub fn status(&self, theme: &Theme) -> (Option<Icon>, Hsla, String) {
        if self.expired {
            (
                Some(Icon::Warning),
                theme.warning,
                "Log in again".to_string(),
            )
        } else if !self.logged_in {
            (None, theme.text_faint, "Not logged in".to_string())
        } else if self.failed > 0 {
            (
                Some(Icon::Warning),
                theme.warning,
                format!("{} not synced", self.failed),
            )
        } else if self.waiting > 0 {
            (
                Some(if self.offline {
                    Icon::Offline
                } else {
                    Icon::Cloud
                }),
                theme.text_muted,
                if self.offline {
                    format!("{} waiting · offline", self.waiting)
                } else {
                    format!("{} waiting", self.waiting)
                },
            )
        } else {
            (Some(Icon::Check), theme.text_faint, "Synced".to_string())
        }
    }
}

impl SettingsView {
    /// Log in with `token`. `queued` says what happens to edits still queued for another
    /// account (#243): `Ask` opens `Confirm::SwitchAccount` instead of logging in.
    pub(crate) fn save_token_and_login(
        &mut self,
        token: AccessToken,
        queued: QueuedEdits,
        cx: &mut Context<Self>,
    ) {
        let sync = self.state.read(cx).services.sync.clone();
        self.form.login_busy = true;
        self.form.login_error = None;
        self.form.switch_token = None;
        let stored = seiton_platform::secrets::StoredToken {
            token: token.token.clone(),
            expires_at: token.expires_at,
        };
        let retry = token.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move { sync.login(token, queued).await });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.form.login_busy = false;
                match result {
                    Ok(Ok(v)) => {
                        if let Err(e) = seiton_platform::secrets::save_token(&stored) {
                            this.form.login_error = Some(format!(
                                "Logged in, but could not save your login to the keyring: {e}"
                            ));
                        }
                        this.state.update(cx, |s, cx| {
                            s.viewer = Some(v.clone());
                            s.auth = AuthState::LoggedIn;
                            // Discarded queue items may have restored entries (#243).
                            s.reload_list();
                            s.flash(format!("Logged in as {}", v.name), false);
                            cx.notify();
                        });
                    }
                    // #243: the queue holds another account's edits: let the user decide.
                    Ok(Err(SyncError::AccountSwitch {
                        previous,
                        next,
                        queued,
                    })) => {
                        this.form.switch_token = Some(retry);
                        cx.emit(SettingsEvent::Confirm(Confirm::SwitchAccount {
                            previous,
                            next,
                            queued,
                        }));
                    }
                    Ok(Err(e)) => this.form.login_error = Some(e.to_string()),
                    Err(e) => this.form.login_error = Some(e.to_string()),
                }
                this.login_changed(cx);
            });
        })
        .detach();
        self.login_changed(cx);
    }

    /// SYNC-02: loopback redirect login with Seiton's AniList client.
    pub(crate) fn login_in_browser(&mut self, cx: &mut Context<Self>) {
        let http = HttpConfig {
            proxy: crate::services::proxy_config(&self.state.read(cx).settings.proxy),
            ..HttpConfig::default()
        };
        self.form.login_busy = true;
        self.form.login_error = None;
        let bind = gpui_tokio::Tokio::spawn(cx, async move {
            LoopbackServer::bind(&LoopbackConfig::default()).await
        });
        cx.spawn(async move |this, cx| {
            let server = match bind.await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.form.login_busy = false;
                        this.form.login_error = Some(e.to_string());
                        this.login_changed(cx);
                    });
                    return;
                }
                Err(_) => return,
            };
            let grant = Grant::for_build();
            let url = authorize_url(CLIENT_ID, &server.redirect_uri(), grant, server.state());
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
                Ok(Ok(token)) => this.save_token_and_login(token, QueuedEdits::Ask, cx),
                Ok(Err(e)) => {
                    this.form.login_busy = false;
                    this.form.login_error = Some(e.to_string());
                    this.login_changed(cx);
                }
                Err(_) => {}
            });
        })
        .detach();
        self.login_changed(cx);
    }

    fn use_pasted_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.form.token.read(cx).value().to_string();
        match parse_pasted_token(&text, AppState::now()) {
            Ok(token) => {
                self.form
                    .token
                    .update(cx, |i, cx| i.set_value("", window, cx));
                self.save_token_and_login(token, QueuedEdits::Ask, cx);
            }
            Err(e) => {
                self.form.login_error = Some(e.to_string());
                self.login_changed(cx);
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
        let queued: Vec<_> = {
            let state = self.state.read(cx);
            state
                .queue
                .iter()
                .take(PENDING_SHOWN)
                .map(|q| q.anime_id)
                .collect()
        };
        self.want_anime(queued, cx);
        let state = self.state.read(cx);
        let settings = state.settings.clone();
        let expired_hint = match &state.auth {
            AuthState::Expired(m) => Some(m.clone()),
            _ => None,
        };
        let form = &self.form;
        let error = form.login_error.clone();
        let (username, token) = (form.username.clone(), form.token.clone());

        // ---- account ----
        let hero = self.account_hero(theme, cx);

        let token_field = div()
            .flex_1()
            .max_w(px(560.0))
            .flex()
            .flex_row()
            .items_start()
            .gap(px(8.0))
            .child(self.field(theme, &token, None));
        let token_field = token_field
            .child(
                btn_ghost(theme, "Use token")
                    .id("use-token")
                    .on_click(cx.listener(|this, _, window, cx| this.use_pasted_token(window, cx))),
            )
            .into_any_element();

        let (other_open, other) = self.fold_trigger("account-other-ways", cx);
        let account = Section::new("AniList account")
            .keywords("login log in logout sign up sync now profile")
            .row_el(
                "AniList account Edits sync to AniList; everything also works offline.",
                hero,
            )
            .when_some(error.or(expired_hint), |s, e| {
                s.child(
                    div()
                        .px(px(ROW_PAD_X))
                        .py(px(12.0))
                        .child(notice_chip(theme, false, e)),
                )
            })
            .stacked(theme, "Access token", "", token_field)
            .advanced()
            .stacked(
                theme,
                "Public list",
                "View a user's list without logging in (read-only).",
                self.field(theme, &username, None).into_any_element(),
            )
            .advanced()
            .fold(
                other_open,
                "Other login options",
                Some("Access token, public list".to_string()),
                other,
            );

        let sync = self.sync_section(theme, &settings, cx);
        vec![account, sync]
    }

    /// The top of the account card: who is logged in and what waits to sync, or how to log in.
    fn account_hero(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let state = self.state.read(cx);
        let viewer = state.viewer.clone();
        let logged_in = matches!(state.auth, AuthState::LoggedIn);
        let sum = sync_summary(state);
        let pending = pending_changes(state, PENDING_SHOWN);
        match viewer.as_ref().filter(|_| logged_in) {
            Some(v) => self.logged_in_card(theme, v, &sum, pending, cx),
            None => self.logged_out_card(theme, &sum, cx),
        }
        .border_b_1()
        .border_color(hairline(0.06))
        .mb(px(-1.0))
    }

    /// Logged in: the name, Sync now and Log out, then the sync state and the first queued
    /// changes.
    fn logged_in_card(
        &mut self,
        theme: &Theme,
        v: &seiton_anilist::Viewer,
        sum: &SyncSummary,
        pending: Vec<(String, String, Option<String>)>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .child(self.viewer_row(theme, v, cx))
            .child(sync_status(theme, sum, pending))
    }

    /// The initial and name of the logged-in user, AniList profile, Sync now and Log out.
    fn viewer_row(
        &mut self,
        theme: &Theme,
        v: &seiton_anilist::Viewer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let profile = profile_name(
            Some(v.name.as_str()),
            &self.state.read(cx).settings.account.username,
        )
        .map(|name| profile_url(&name));
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(16.0))
            .px(px(ROW_PAD_X))
            .py(px(20.0))
            .child(
                div()
                    .size(px(48.0))
                    .flex_none()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme.accent_strong)
                    .text_color(theme.on_accent)
                    .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(
                        v.name
                            .chars()
                            .next()
                            .unwrap_or('?')
                            .to_uppercase()
                            .to_string(),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .text_size(ui_size(layout::TEXT_TITLE + 1.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(v.name.clone()),
            )
            .when_some(profile, |el, url| {
                el.child(
                    btn_ghost(theme, "AniList profile")
                        .id("account-anilist-profile")
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            })
            .child(
                btn_ghost(theme, "Sync now")
                    .id("account-sync-now")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.read(cx).services.sync.synchronize();
                    })),
            )
            .child(
                btn_ghost(theme, "Log out")
                    .id("logout")
                    .on_click(cx.listener(|this, _, _, cx| this.logout(cx))),
            )
    }

    /// Not logged in (or the login expired): why to connect, and the login buttons.
    fn logged_out_card(
        &mut self,
        theme: &Theme,
        sum: &SyncSummary,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let login_buttons = self.login_buttons(theme, cx);
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(12.0))
            .px(px(24.0))
            .py(px(28.0))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_TITLE + 2.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(if sum.expired {
                        "Log in to AniList again"
                    } else {
                        "Log in to AniList"
                    }),
            )
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child("Works offline; log in to sync your list."),
            )
            .child(login_buttons)
    }

    /// Log in to AniList (busy while the browser login runs) and Create an account.
    fn login_buttons(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let busy = self.form.login_busy;
        let profile = profile_name(None, &self.state.read(cx).settings.account.username)
            .map(|name| profile_url(&name));
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                btn_primary(
                    theme,
                    if busy {
                        "Waiting for browser\u{2026}"
                    } else {
                        "Log in"
                    },
                )
                .id("login")
                .when(!busy, |el| {
                    el.on_click(cx.listener(|this, _, _, cx| this.login_in_browser(cx)))
                }),
            )
            // SET-ACC-01: a way to sign up when there is no account yet.
            .child(
                btn_ghost(theme, "Create an account")
                    .id("signup")
                    .on_click(|_, _, cx| cx.open_url(SIGNUP_URL)),
            )
            .when_some(profile, |el, url| {
                el.child(
                    btn_ghost(theme, "AniList profile")
                        .id("account-anilist-profile")
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            })
    }

    /// Synchronization switches.
    fn sync_section(
        &mut self,
        theme: &Theme,
        settings: &seiton_store::Settings,
        cx: &mut Context<Self>,
    ) -> Section {
        Section::new("Sync")
            .row(
                theme,
                "Sync automatically",
                "",
                self.setting_toggle(
                    theme,
                    "sync-enabled",
                    settings.account.sync_enabled,
                    |s, v| s.account.sync_enabled = v,
                    cx,
                ),
            )
            .sub(
                theme,
                "Sync at startup",
                "",
                self.setting_toggle(
                    theme,
                    "sync-startup",
                    settings.account.sync_at_startup,
                    |s, v| s.account.sync_at_startup = v,
                    cx,
                ),
                settings.account.sync_enabled,
            )
    }
}

/// What waits to sync, in one sentence.
fn sync_line(sum: &SyncSummary) -> String {
    let changes = |n: usize| {
        if n == 1 {
            "1 change".to_string()
        } else {
            format!("{n} changes")
        }
    };
    if sum.failed > 0 {
        let pronoun = if sum.failed == 1 { "it" } else { "them" };
        format!(
            "AniList rejected {}. Fix {pronoun} on the anime's page, then sync again.",
            changes(sum.failed)
        )
    } else if sum.waiting > 0 && sum.offline {
        let pronoun = if sum.waiting == 1 { "it" } else { "them" };
        format!(
            "{} waiting to sync. You're offline; Seiton sends {pronoun} when the connection is \
             back.",
            changes(sum.waiting)
        )
    } else if sum.waiting > 0 {
        format!("{} waiting to sync.", changes(sum.waiting))
    } else {
        "Everything is synced.".to_string()
    }
}

/// The sync state and the first queued changes.
fn sync_status(
    theme: &Theme,
    sum: &SyncSummary,
    pending: Vec<(String, String, Option<String>)>,
) -> gpui::Div {
    let (glyph, color, _) = sum.status(theme);
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .px(px(ROW_PAD_X))
        .py(px(16.0))
        .border_t_1()
        .border_color(hairline(0.06))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .text_size(ui_size(layout::TEXT_BODY))
                .text_color(theme.text_muted)
                .when_some(glyph, |el, g| {
                    el.child(icon(g).size(px(14.0)).text_color(color))
                })
                .child(div().flex_1().min_w_0().child(sync_line(sum))),
        )
        .children(
            pending
                .into_iter()
                .map(|change| pending_row(theme, change, sum.offline)),
        )
}

/// One queued change: the anime, what changed and why it failed.
fn pending_row(
    theme: &Theme,
    (title, what, error): (String, String, Option<String>),
    offline: bool,
) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .pl(px(22.0))
        .text_size(ui_size(layout::TEXT_SMALL))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(score_text(theme, format!("{title} · {what}"))),
        )
        // Offline errors are just "no connection": not worth showing.
        .when_some(error.filter(|_| !offline), |el, e| {
            el.child(
                div()
                    .max_w(gpui::relative(0.45))
                    .truncate()
                    .text_color(theme.warning)
                    .child(e),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_link() {
        assert_eq!(profile_name(Some("Teun"), "other").as_deref(), Some("Teun"));
        assert_eq!(profile_name(None, " pub ").as_deref(), Some("pub"));
        assert_eq!(profile_name(Some(""), ""), None);
        assert_eq!(profile_url("Teun"), "https://anilist.co/user/Teun/");
        assert_eq!(profile_url("a b/c"), "https://anilist.co/user/a%20b%2Fc/");
    }
}
