//! Settings > Startup, Notifications, Content and History (SET-APP-08, SHELL-09/12, AIR-06,
//! SYNC-11/12, HIST-04).

use gpui::{
    AnyElement, Context, Div, ElementId, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use seiton_store::Settings;
use seiton_ui::menu::{float, popover_card, select_row, select_trigger};
use seiton_ui::theme::Theme;
use seiton_ui::toggle::toggle_switch;

use super::section_title;
use super::settings::{setting_row, settings_card};
use crate::shell::Shell;

/// HIST-04 choices (0 = keep everything).
const HISTORY_LIMITS: [(u32, &str); 5] = [
    (0, "Keep everything"),
    (100, "100 items"),
    (500, "500 items"),
    (1000, "1000 items"),
    (5000, "5000 items"),
];

impl Shell {
    fn system_toggle(
        &mut self,
        theme: &Theme,
        key: &'static str,
        on: bool,
        set: fn(&mut Settings, bool),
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

    pub(crate) fn settings_system(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let s = self.state.read(cx).settings.clone();

        let autostart = toggle_switch(theme, "autostart", s.startup.autostart)
            .id("autostart-switch")
            .on_click(cx.listener(move |this, _, _, cx| {
                let on = !this.state.read(cx).settings.startup.autostart;
                this.state.update(cx, |s, cx| {
                    crate::system::set_autostart(s, on);
                    cx.notify();
                });
            }))
            .into_any_element();
        let startup = settings_card(theme)
            .child(setting_row(
                theme,
                "Start at login",
                "Launch Seiton when you sign in to your computer.",
                autostart,
            ))
            .child(setting_row(
                theme,
                "Check for updates",
                "Look for a new Seiton release on GitHub at startup. Nothing is downloaded.",
                self.system_toggle(
                    theme,
                    "check-updates",
                    s.startup.check_updates,
                    |s, v| s.startup.check_updates = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Scan library at startup",
                "Look for new episodes in your library folders when Seiton starts.",
                self.system_toggle(
                    theme,
                    "scan-startup",
                    s.library.scan_at_startup,
                    |s, v| s.library.scan_at_startup = v,
                    cx,
                ),
            ));

        let notifications = settings_card(theme)
            .child(setting_row(
                theme,
                "New episodes",
                "Notify when an episode of an anime you are watching airs (from the cached schedule).",
                self.system_toggle(
                    theme,
                    "notify-airing",
                    s.notifications.new_episodes,
                    |s, v| s.notifications.new_episodes = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Failed updates",
                "Notify when AniList rejects a change; click the notification to retry.",
                self.system_toggle(
                    theme,
                    "notify-failed",
                    s.notifications.failed_updates,
                    |s, v| s.notifications.failed_updates = v,
                    cx,
                ),
            ))
            .child(setting_row(
                theme,
                "Torrents",
                "Notify about new torrents, the auto-downloader, download errors and an \
                 unreachable torrent client.",
                self.system_toggle(
                    theme,
                    "notify-torrents",
                    s.notifications.torrents,
                    |s, v| s.notifications.torrents = v,
                    cx,
                ),
            ));

        let content = settings_card(theme).child(setting_row(
            theme,
            "Show adult content",
            "Include adult (18+) anime in search, seasons and the airing schedule.",
            self.system_toggle(
                theme,
                "show-adult",
                s.content.show_adult,
                |s, v| s.content.show_adult = v,
                cx,
            ),
        ));

        let history = settings_card(theme).child(setting_row(
            theme,
            "History size",
            "Older history items are deleted beyond this number. Your list is not affected.",
            self.history_limit_select(theme, s.history.limit, cx),
        ));

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(section_title(theme, "Startup"))
            .child(startup)
            .child(section_title(theme, "Notifications"))
            .child(notifications)
            .child(section_title(theme, "Content"))
            .child(content)
            .child(section_title(theme, "History"))
            .child(history)
    }
}
