//! Settings > General: title language, startup and tray (SET-APP-08, SHELL-09/12), the airing,
//! sync and torrent notifications (AIR-06, SYNC-11/12) and adult content. Notifications about
//! recognized episodes (SET-REC-04, NP-13) are under Playback.

use gpui::{Context, InteractiveElement as _, IntoElement as _, StatefulInteractiveElement as _};
use seiton_core::TitleLanguage;
use seiton_ui::theme::Theme;
use seiton_ui::toggle::toggle_switch;

use super::SettingsView;
use super::kit::Section;

impl SettingsView {
    pub(super) fn settings_general(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        let s = self.state.read(cx).settings.clone();

        let language = self.segmented(
            theme,
            "title-language",
            &[
                (TitleLanguage::Romaji, "Romaji"),
                (TitleLanguage::English, "English"),
                (TitleLanguage::Native, "Native"),
            ],
            s.app.title_language,
            |this, v, cx| {
                this.update_settings(cx, |s| s.app.title_language = v);
                // The list caches display titles.
                this.state.update(cx, |s, cx| {
                    s.reload_list();
                    cx.notify();
                });
            },
            cx,
        );
        // SET-APP-01: title language.
        let display = Section::new("Display").row(theme, "Title language", "", language);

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
        // SET-APP-05: start minimized, close and minimize to tray.
        let startup = Section::new("Startup and tray")
            .row(theme, "Start at login", "", autostart)
            .row(
                theme,
                "Start minimized",
                "",
                self.setting_toggle(
                    theme,
                    "start-min",
                    s.app.start_minimized,
                    |s, v| s.app.start_minimized = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Close to tray",
                "",
                self.setting_toggle(
                    theme,
                    "close-tray",
                    s.app.close_to_tray,
                    |s, v| s.app.close_to_tray = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Minimize to tray",
                "",
                self.setting_toggle(
                    theme,
                    "min-tray",
                    s.app.minimize_to_tray,
                    |s, v| s.app.minimize_to_tray = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Check for updates at startup",
                "Notifies once when a new release is out.",
                self.setting_toggle(
                    theme,
                    "check-updates",
                    s.startup.check_updates,
                    |s, v| s.startup.check_updates = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Download updates automatically",
                "Downloads verified updates in the background and waits for you to restart.",
                self.setting_toggle(
                    theme,
                    "auto-update",
                    s.startup.auto_update,
                    |s, v| s.startup.auto_update = v,
                    cx,
                ),
            );

        let notifications = Section::new("Notifications")
            .row(
                theme,
                "New episodes",
                "When an episode you're watching airs.",
                self.setting_toggle(
                    theme,
                    "notify-airing",
                    s.notifications.new_episodes,
                    |s, v| s.notifications.new_episodes = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Failed syncs",
                "When AniList rejects a change. Click to retry.",
                self.setting_toggle(
                    theme,
                    "notify-failed",
                    s.notifications.failed_updates,
                    |s, v| s.notifications.failed_updates = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Torrents",
                "New releases, automatic downloads, and client errors.",
                self.setting_toggle(
                    theme,
                    "notify-torrents",
                    s.notifications.torrents,
                    |s, v| s.notifications.torrents = v,
                    cx,
                ),
            );

        let content = Section::new("Content").row(
            theme,
            "Show adult content",
            "Include 18+ anime in search, seasons, and schedule.",
            self.setting_toggle(
                theme,
                "show-adult",
                s.content.show_adult,
                |s, v| s.content.show_adult = v,
                cx,
            ),
        );

        vec![display, startup, notifications, content]
    }
}
