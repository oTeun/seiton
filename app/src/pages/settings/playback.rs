//! Settings > Playback: the mpv executable, IPC name and arguments (SET-MPV-01) and adding
//! the IPC server to mpv.conf (DET-18).

use gpui::{
    Context, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_base::input::InputState;
use seiton_ui::button::btn_ghost;
use seiton_ui::input::text_input;
use seiton_ui::theme::Theme;

use super::kit::{Section, card_actions};
use crate::shell::Shell;

impl Shell {
    fn save_mpv(&mut self, cx: &mut Context<Self>) {
        let f = &self.pages.settings.more;
        let path = f.mpv_path.read(cx).value().trim().to_string();
        let ipc = f.mpv_ipc.read(cx).value().trim().to_string();
        let args = f.mpv_args.read(cx).value().to_string();
        self.update_settings(cx, |s| {
            s.mpv.path = (!path.is_empty()).then(|| path.into());
            s.mpv.ipc_name = if ipc.is_empty() {
                "seiton-mpv".into()
            } else {
                ipc
            };
            s.mpv.extra_args = args.split_whitespace().map(str::to_owned).collect();
        });
        self.state
            .update(cx, |s, _| s.flash("mpv settings saved.", false));
    }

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
        let field = |e: &Entity<InputState>, w: f32| div().w(px(w)).child(text_input(theme, e));
        let mpv = Section::new("mpv")
            .keywords("player video")
            .row(
                theme,
                "mpv executable",
                "Leave empty to use mpv from PATH.",
                field(&mpv_path, 300.0).into_any_element(),
            )
            .row(
                theme,
                "IPC name",
                "Pipe (Windows) or socket name Seiton connects to.",
                field(&mpv_ipc, 200.0).into_any_element(),
            )
            .row(
                theme,
                "Extra arguments",
                "Passed to mpv when Seiton starts playback.",
                field(&mpv_args, 300.0).into_any_element(),
            )
            .child(
                card_actions()
                    .child(
                        btn_ghost(theme, "Add to mpv.conf")
                            .id("mpv-conf")
                            .on_click(cx.listener(|this, _, _, cx| this.add_to_mpv_conf(cx))),
                    )
                    .child(
                        btn_ghost(theme, "Save mpv settings")
                            .id("mpv-save")
                            .on_click(cx.listener(|this, _, _, cx| this.save_mpv(cx))),
                    ),
            );
        vec![mpv]
    }
}
