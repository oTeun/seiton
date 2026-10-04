//! Settings > General: title language, startup and tray (SET-APP-08, SHELL-09/12), every
//! notification switch (AIR-06, SYNC-11/12, SET-REC-04, NP-13) and adult content.

use gpui::{
    Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use seiton_core::TitleLanguage;
use seiton_ui::badge::notice_chip;
use seiton_ui::button::btn_ghost;
use seiton_ui::input::text_input;
use seiton_ui::theme::Theme;
use seiton_ui::toggle::toggle_switch;

use super::kit::Section;
use crate::shell::Shell;

impl Shell {
    pub(super) fn settings_general(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        let s = self.state.read(cx).settings.clone();

        let language = self.choice_then(
            theme,
            "title-language",
            &[
                (TitleLanguage::Romaji, "Romaji"),
                (TitleLanguage::English, "English"),
                (TitleLanguage::Native, "Native"),
            ],
            s.app.title_language,
            |s, v| s.app.title_language = v,
            // The list caches display titles.
            |this, cx| {
                this.state.update(cx, |s, cx| {
                    s.reload_list();
                    cx.notify();
                });
            },
            cx,
        );
        let display = Section::new("Display").row(
            theme,
            "Title language",
            "How anime titles are displayed.",
            language,
        );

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
        let startup = Section::new("Startup and tray")
            .row(
                theme,
                "Start at login",
                "Launch Seiton when you sign in to your computer.",
                autostart,
            )
            .row(
                theme,
                "Start minimized",
                "Start in the tray.",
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
                "Keep running in the tray when the window is closed.",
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
                "Hide the window in the tray when minimized.",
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
                "Check for updates",
                "Look for a new Seiton release on GitHub at startup. Nothing is downloaded.",
                self.setting_toggle(
                    theme,
                    "check-updates",
                    s.startup.check_updates,
                    |s, v| s.startup.check_updates = v,
                    cx,
                ),
            );

        let format = self.pages.library_settings.notify_format.clone();
        let notify_error = self.pages.library_settings.error.clone();
        let notifications = Section::new("Notifications")
            .when_some(notify_error, |s, e| s.notice(notice_chip(theme, false, e)))
            .row(
                theme,
                "New episodes",
                "Notify when an episode of an anime you are watching airs (from the cached schedule).",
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
                "Failed updates",
                "Notify when AniList rejects a change; click the notification to retry.",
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
                "Notify about new torrents, the auto-downloader, download errors and an \
                 unreachable torrent client.",
                self.setting_toggle(
                    theme,
                    "notify-torrents",
                    s.notifications.torrents,
                    |s, v| s.notifications.torrents = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Recognized episodes",
                "Show a notification for each episode Seiton recognizes.",
                self.setting_toggle(
                    theme,
                    "rec-notify-ok",
                    s.recognition.notify_recognized,
                    |s, v| s.recognition.notify_recognized = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Unrecognized media",
                "Show a notification when a playing file matches nothing on your list.",
                self.setting_toggle(
                    theme,
                    "rec-notify-fail",
                    s.recognition.notify_not_recognized,
                    |s, v| s.recognition.notify_not_recognized = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Show Seiton when recognized",
                "Bring the window forward to the now-playing bar.",
                self.setting_toggle(
                    theme,
                    "rec-show-ok",
                    s.recognition.show_on_recognized,
                    |s, v| s.recognition.show_on_recognized = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Show Seiton when not recognized",
                "Bring the window forward to pick the right anime.",
                self.setting_toggle(
                    theme,
                    "rec-show-fail",
                    s.recognition.show_on_not_recognized,
                    |s, v| s.recognition.show_on_not_recognized = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Notification text",
                "%title%, %episode%, %total%, %group%, %resolution% and %file% are replaced.",
                div()
                    .w(px(320.0))
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(div().flex_1().child(text_input(theme, &format)))
                    .child(
                        btn_ghost(theme, "Save")
                            .id("notify-format-save")
                            .on_click(cx.listener(|this, _, _, cx| this.save_library_numbers(cx))),
                    )
                    .into_any_element(),
            );

        let content = Section::new("Content").row(
            theme,
            "Show adult content",
            "Include adult (18+) anime in search, seasons and the airing schedule.",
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
