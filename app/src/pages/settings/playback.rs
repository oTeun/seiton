//! Settings > Playback: the mpv executable, IPC name and arguments (SET-MPV-01), adding the
//! IPC server to mpv.conf (DET-18), recognition and the list update triggers
//! (SET-REC-01..03), and the notifications after recognizing an episode (SET-REC-04, NP-13).

use gpui::{Context, InteractiveElement as _, IntoElement as _, StatefulInteractiveElement as _};
use seiton_store::Settings;
use seiton_store::settings::{EpisodeAhead, PlayerBackend};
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
        let (mpv_path, mpv_ipc, mpv_args) =
            (f.mpv_path.clone(), f.mpv_ipc.clone(), f.mpv_args.clone());
        let streams = self.state.read(cx).torrent.settings.download.client
            == seiton_torrent::ClientKind::Builtin;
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
        let builtin_enabled = crate::player_runtime::BuiltinPlayer::compiled();
        let is_builtin = builtin_enabled && s.mpv.backend == PlayerBackend::Builtin;

        let mut section = Section::new(if builtin_enabled { "Player" } else { "mpv" })
            .keywords("player video builtin libmpv install setup detect");
        if builtin_enabled {
            section = section.row(
                theme,
                "Video player",
                "",
                self.choice(
                    theme,
                    "player-backend",
                    &[
                        (PlayerBackend::Builtin, "Built-in"),
                        (PlayerBackend::External, "External mpv"),
                    ],
                    s.mpv.backend,
                    |s, v| s.mpv.backend = v,
                    cx,
                ),
            );
        }
        if !is_builtin {
            section = section
                .row(
                    theme,
                    "Check my mpv setup",
                    "",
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
                    self.path_field(theme, &mpv_path, cx).into_any_element(),
                )
                .stacked(
                    theme,
                    "Extra arguments",
                    "",
                    self.field(theme, &mpv_args, None).into_any_element(),
                );
        }
        section = section.row(
            theme,
            "Resume playback",
            "Turning off clears saved positions.",
            resume,
        );
        if is_builtin {
            section = section.row(
                theme,
                "Auto-play next episode",
                "",
                self.setting_toggle(
                    theme,
                    "mpv-auto-next",
                    s.mpv.auto_next,
                    |s, v| s.mpv.auto_next = v,
                    cx,
                ),
            );
            if cfg!(feature = "stream-playback") && streams {
                section = section.row(
                    theme,
                    "Preload next episode",
                    "Removed after a day if not watched.",
                    self.setting_toggle(
                        theme,
                        "mpv-preload-next",
                        s.mpv.preload_next,
                        |s, v| s.mpv.preload_next = v,
                        cx,
                    ),
                );
            }
        }
        if !is_builtin {
            section = section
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
                    "",
                    self.field(theme, &mpv_ipc, Some(220.0)).into_any_element(),
                )
                .advanced()
                .fold(advanced_open, "Advanced", None, advanced);
        }
        section
    }

    /// Updating your list (moved from Library): recognition and when the list updates.
    fn updating_section(&mut self, theme: &Theme, s: &Settings, cx: &mut Context<Self>) -> Section {
        let percent = self.form.more.percent.clone();
        let on = s.recognition.detection_enabled;
        let is_builtin = crate::player_runtime::BuiltinPlayer::compiled()
            && s.mpv.backend == PlayerBackend::Builtin;
        Section::new("Updating your list")
            .keywords("recognition mpv update list watched detect")
            .row(
                theme,
                if is_builtin {
                    "Update list while watching"
                } else {
                    "Detect media playing in mpv"
                },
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

    /// After recognizing an episode (moved from General): notifications.
    fn after_recognizing_section(
        &mut self,
        theme: &Theme,
        s: &Settings,
        cx: &mut Context<Self>,
    ) -> Section {
        Section::new("After recognizing an episode")
            .keywords("notification notify")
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
            .row(
                theme,
                "Notify when unrecognized",
                "",
                self.setting_toggle(
                    theme,
                    "rec-notify-fail",
                    s.recognition.notify_not_recognized,
                    |s, v| s.recognition.notify_not_recognized = v,
                    cx,
                ),
            )
    }
}
