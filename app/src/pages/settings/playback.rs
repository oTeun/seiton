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
        let msg = self.mpv_conf_add(cx);
        self.state.update(cx, |s, cx| {
            s.flash(msg.0, msg.1);
            cx.notify();
        });
    }

    /// [`Self::add_to_mpv_conf`] without the toast: the message and whether it failed. Also
    /// used by the setup helper (#291).
    pub(crate) fn mpv_conf_add(&mut self, cx: &mut Context<Self>) -> (String, bool) {
        let (exe, name) = {
            let m = &self.state.read(cx).settings.mpv;
            (m.path.clone(), m.ipc_name.clone())
        };
        match seiton_player::launch::config_path(exe.as_deref()) {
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
        }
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
            .keywords("player video install setup detect")
            .row(
                theme,
                "Check my mpv setup",
                "Finds mpv, checks that Seiton can start and see it, and fixes what it can.",
                btn_ghost(theme, "Check setup…")
                    .id("mpv-setup")
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(super::SettingsEvent::OpenSetupHelper(
                            crate::setup_helper::Tool::Mpv,
                        ));
                    }))
                    .into_any_element(),
            )
            .stacked(
                theme,
                "mpv executable",
                "Leave empty to find mpv automatically.",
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
                "Resume playback",
                "Turning off clears saved positions.",
                resume,
            )
            .row(
                theme,
                "Detect external mpv",
                "Adds IPC config to mpv.conf so Seiton sees external mpv windows.",
                btn_ghost(theme, "Add to mpv.conf")
                    .id("mpv-conf")
                    .on_click(cx.listener(|this, _, _, cx| this.add_to_mpv_conf(cx)))
                    .into_any_element(),
            )
            .row(
                theme,
                "IPC name",
                if cfg!(windows) {
                    "Named pipe name."
                } else {
                    "Socket name."
                },
                self.field(theme, &mpv_ipc, Some(220.0)).into_any_element(),
            )
            .advanced()
            .row(
                theme,
                "mpv poll interval (seconds)",
                "",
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
                "",
                self.field(theme, &percent, Some(90.0)).into_any_element(),
                on,
            )
            .sub(
                theme,
                "Update after delay (seconds)",
                "Empty to disable; 0 updates immediately.",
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
                "Pause update timer while video is paused",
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
                "",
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
                "When skipping ahead",
                "When playing past your next unwatched episode.",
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
                "Notify when recognized",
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
                "Variables: %title%, %episode%, %total%, %group%, %resolution%, %file%.",
                self.field(theme, &format, None).into_any_element(),
                s.recognition.notify_recognized,
            )
            .row(
                theme,
                "Notify when unrecognized",
                "When a playing file doesn't match your list.",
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
                "Focus Seiton when recognized",
                "",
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
                "Focus Seiton when unrecognized",
                "Lets you pick the right anime.",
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
