//! Settings > Playback: the mpv executable, IPC name and arguments (SET-MPV-01) and adding
//! the IPC server to mpv.conf (DET-18).

use gpui::{Context, InteractiveElement as _, IntoElement as _, StatefulInteractiveElement as _};
use seiton_ui::button::btn_ghost;
use seiton_ui::theme::Theme;

use super::kit::Section;
use crate::shell::Shell;

impl Shell {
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
        let f = &self.pages.settings.more;
        let (mpv_path, mpv_ipc, mpv_args) =
            (f.mpv_path.clone(), f.mpv_ipc.clone(), f.mpv_args.clone());
        let mpv = Section::new("mpv")
            .keywords("player video")
            .row(
                theme,
                "mpv executable",
                "Leave empty to use mpv from PATH.",
                self.path_field(theme, &mpv_path, false, cx)
                    .into_any_element(),
            )
            .row(
                theme,
                "IPC name",
                "Pipe (Windows) or socket name Seiton connects to.",
                self.field(theme, &mpv_ipc, Some(220.0)).into_any_element(),
            )
            .row(
                theme,
                "Extra arguments",
                "Passed to mpv when Seiton starts playback.",
                self.field(theme, &mpv_args, None).into_any_element(),
            )
            .row(
                theme,
                "mpv started elsewhere",
                "Add the IPC server to mpv.conf so Seiton also sees mpv you start yourself.",
                btn_ghost(theme, "Add to mpv.conf")
                    .id("mpv-conf")
                    .on_click(cx.listener(|this, _, _, cx| this.add_to_mpv_conf(cx)))
                    .into_any_element(),
            );
        vec![mpv]
    }
}
