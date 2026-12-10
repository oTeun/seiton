//! Settings > Playback: the mpv executable, IPC name and arguments (SET-MPV-01), adding the
//! IPC server to mpv.conf (DET-18), recognition and the list update triggers
//! (SET-REC-01..03), and what happens after an episode is recognized (SET-REC-04, NP-13).

use gpui::{Context, InteractiveElement as _, IntoElement as _, StatefulInteractiveElement as _};
use seiton_store::Settings;
use seiton_store::settings::EpisodeAhead;
use seiton_ui::button::btn_ghost;
use seiton_ui::theme::Theme;
use seiton_ui::toggle::toggle_switch;

use super::SettingsView;
use super::kit::Section;

impl SettingsView {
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

    pub(super) fn settings_playback(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        let s = self.state.read(cx).settings.clone();
        vec![
            self.mpv_section(theme, &s, cx),
            self.updating_section(theme, &s, cx),
            self.after_recognizing_section(theme, &s, cx),
        ]
    }

    /// mpv: where it is, its arguments, resuming and IPC.
    fn mpv_section(&mut self, theme: &Theme, s: &Settings, cx: &mut Context<Self>) -> Section {
        let f = &self.form.more;
        let (mpv_path, mpv_ipc, mpv_args, poll) = (
            f.mpv_path.clone(),
            f.mpv_ipc.clone(),
            f.mpv_args.clone(),
            f.poll.clone(),
        );
        // #146: turning resume off also forgets the saved positions.
        let resume_on = s.mpv.resume;
        let resume = toggle_switch(theme, "mpv-resume", resume_on)
            .id("mpv-resume-switch")
            .on_click(cx.listener(move |this, _, _, cx| {
                this.update_settings(cx, |s| s.mpv.resume = !resume_on);
                if resume_on {
                    this.state.update(cx, |s, _| s.clear_positions());
                }
            }))
            .into_any_element();
        let (advanced_open, advanced) = self.fold_trigger("playback-mpv-advanced", cx);
        Section::new("mpv")
            .keywords("player video")
            .stacked(
                theme,
                "mpv executable",
                "Leave empty to use mpv from PATH.",
                self.path_field(theme, &mpv_path, false, cx)
                    .into_any_element(),
            )
            .stacked(
                theme,
                "Extra arguments",
                "",
                self.field(theme, &mpv_args, None).into_any_element(),
            )
            .row(
                theme,
                "Resume episodes where I stopped",
                "Seiton starts an unwatched episode where you left it. Off forgets every spot.",
                resume,
            )
            .row(
                theme,
                "Detect mpv you start yourself",
                "Adds the IPC server to mpv.conf so Seiton also sees mpv started outside Seiton.",
                btn_ghost(theme, "Add to mpv.conf")
                    .id("mpv-conf")
                    .on_click(cx.listener(|this, _, _, cx| this.add_to_mpv_conf(cx)))
                    .into_any_element(),
            )
            .row(
                theme,
                "IPC name",
                "Pipe (Windows) or socket name Seiton connects to.",
                self.field(theme, &mpv_ipc, Some(220.0)).into_any_element(),
            )
            .advanced()
            .row(
                theme,
                "Check for mpv every (seconds)",
                "How often Seiton looks for a running mpv, 1-60.",
                self.field(theme, &poll, Some(90.0)).into_any_element(),
            )
            .advanced()
            .fold(advanced_open, "Advanced", None, advanced)
    }

    /// Updating your list (moved from Library): recognition and when the list updates.
    fn updating_section(&mut self, theme: &Theme, s: &Settings, cx: &mut Context<Self>) -> Section {
        let (delay, percent) = (self.form.more.delay.clone(), self.form.more.percent.clone());
        let on = s.recognition.detection_enabled;
        Section::new("Updating your list")
            .keywords("recognition mpv update list watched detect")
            .row(
                theme,
                "Detect media playing in mpv",
                "",
                self.setting_toggle(
                    theme,
                    "rec-enabled",
                    on,
                    |s, v| s.recognition.detection_enabled = v,
                    cx,
                ),
            )
            .sub(
                theme,
                "Update after watching (percent)",
                "Update the list once this much of the episode was watched.",
                self.field(theme, &percent, Some(90.0)).into_any_element(),
                on,
            )
            .sub(
                theme,
                "Or after (seconds)",
                "Optional countdown that also updates; empty is off, 0 updates at once.",
                self.field(theme, &delay, Some(90.0)).into_any_element(),
                on,
            )
            .sub(
                theme,
                "Wait for mpv to close",
                "",
                self.setting_toggle(
                    theme,
                    "rec-wait-close",
                    s.recognition.wait_for_close,
                    |s, v| s.recognition.wait_for_close = v,
                    cx,
                ),
                on,
            )
            .sub(
                theme,
                "Pause the countdown while paused",
                "",
                self.setting_toggle(
                    theme,
                    "rec-pause",
                    s.recognition.pause_countdown_while_paused,
                    |s, v| s.recognition.pause_countdown_while_paused = v,
                    cx,
                ),
                on,
            )
            .sub(
                theme,
                "Ask before updating",
                "Show Update / Cancel instead of updating automatically.",
                self.setting_toggle(
                    theme,
                    "rec-confirm",
                    s.recognition.ask_confirmation,
                    |s, v| s.recognition.ask_confirmation = v,
                    cx,
                ),
                on,
            )
            .sub(
                theme,
                "Ignore files outside library folders",
                "",
                self.setting_toggle(
                    theme,
                    "rec-library-only",
                    s.recognition.ignore_outside_library,
                    |s, v| s.recognition.ignore_outside_library = v,
                    cx,
                ),
                on,
            )
            .sub(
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
                on,
            )
    }

    /// After recognizing an episode (moved from General): notifications and the window.
    fn after_recognizing_section(
        &mut self,
        theme: &Theme,
        s: &Settings,
        cx: &mut Context<Self>,
    ) -> Section {
        let format = self.library.notify_format.clone();
        Section::new("After recognizing an episode")
            .keywords("notification notify window")
            .row(
                theme,
                "Recognized episodes",
                "",
                self.setting_toggle(
                    theme,
                    "rec-notify-ok",
                    s.recognition.notify_recognized,
                    |s, v| s.recognition.notify_recognized = v,
                    cx,
                ),
            )
            .sub_stacked(
                theme,
                "Notification text",
                "%title%, %episode%, %total%, %group%, %resolution% and %file% are replaced.",
                self.field(theme, &format, None).into_any_element(),
                s.recognition.notify_recognized,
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
    }
}
