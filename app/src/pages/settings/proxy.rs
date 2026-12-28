//! The fields of a SOCKS5 or HTTP proxy, for the app's (Settings > Network) and for that of the
//! built-in torrent client (Settings > Torrents).

use gpui::{
    Context, Div, Entity, IntoElement as _, ParentElement as _, Styled as _, Window, div, px,
};
use gpui_base::input::InputState;
use seiton_ui::theme::Theme;

use super::kit::Section;
use super::torrents::masked;
use super::{SettingsView, bind, validate};
use crate::pages::text_field;
use crate::pages::torrents::set_input;

/// One field that was changed.
pub(super) enum ProxyEdit {
    Host(String),
    Port(u16),
    Username(String),
    Password(String),
}

#[derive(Clone)]
pub struct ProxyForm {
    host: Entity<InputState>,
    port: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
}

impl ProxyForm {
    /// `save` stores a change.
    pub(super) fn new(
        window: &mut Window,
        cx: &mut Context<SettingsView>,
        save: fn(&mut SettingsView, ProxyEdit, &mut Context<SettingsView>),
    ) -> Self {
        let f = Self {
            host: text_field(window, cx, "Host"),
            port: text_field(window, cx, "Port"),
            username: text_field(window, cx, "Username"),
            password: masked(window, cx, "Password"),
        };
        bind(
            window,
            cx,
            "Proxy host",
            &f.host,
            validate::proxy_host,
            move |this, v, _, cx| save(this, ProxyEdit::Host(v), cx),
        );
        bind(
            window,
            cx,
            "Proxy port",
            &f.port,
            validate::port,
            move |this, v, _, cx| save(this, ProxyEdit::Port(v), cx),
        );
        bind(
            window,
            cx,
            "Proxy username",
            &f.username,
            validate::trimmed,
            move |this, v, _, cx| save(this, ProxyEdit::Username(v), cx),
        );
        bind(
            window,
            cx,
            "Proxy password",
            &f.password,
            validate::raw,
            move |this, v, _, cx| save(this, ProxyEdit::Password(v), cx),
        );
        f
    }

    /// Load the current values into the fields.
    pub(super) fn set(
        &self,
        (host, port, username, password): (&str, u16, &str, &str),
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        let port = if port == 0 {
            String::new()
        } else {
            port.to_string()
        };
        set_input(&self.host, host, window, cx);
        set_input(&self.port, port, window, cx);
        set_input(&self.username, username, window, cx);
        set_input(&self.password, password, window, cx);
    }
}

impl SettingsView {
    /// The rows of a proxy that is on. Stacked so multi-field rows don't crush their labels
    /// (#348).
    pub(super) fn proxy_rows(&self, section: Section, theme: &Theme, f: &ProxyForm) -> Section {
        let pair = |first: Div, second: Div| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_start()
                .gap(px(8.0))
                .child(first)
                .child(second)
        };
        let server = pair(
            self.field(theme, &f.host, None),
            self.field(theme, &f.port, Some(90.0)),
        );
        let login = pair(
            self.field(theme, &f.username, None),
            self.field(theme, &f.password, None),
        );
        section
            .stacked(theme, "Proxy server", "", server.into_any_element())
            .found_by("socks5 host port")
            .stacked(theme, "Proxy authentication", "", login.into_any_element())
            .found_by("socks5 username password login")
    }

    /// A proxy password goes to the OS keyring, not to the settings (#249). `false`, with a
    /// message, when that fails.
    pub(super) fn save_proxy_password(
        &mut self,
        account: &str,
        password: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let saved = seiton_platform::secrets::save_secret(account, password);
        if let Err(e) = &saved {
            self.state.update(cx, |s, cx| {
                s.flash(
                    format!("Could not store the proxy password in the keyring: {e}"),
                    true,
                );
                cx.notify();
            });
        }
        saved.is_ok()
    }
}
