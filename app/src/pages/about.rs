//! Settings > About: version, licence, data folder and the third-party notices (UI-15).
//! The notices are embedded in the binary so they are available offline and in a bare exe.

use gpui::{
    Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use seiton_ui::button::btn_ghost;
use seiton_ui::theme::Theme;

use super::settings::{setting_row, settings_card};
use crate::shell::Shell;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const SOURCE_URL: &str = "https://github.com/oTeun/seiton";
const NOTICES: &str = include_str!("../../../THIRD_PARTY_NOTICES.md");
const LICENSE: &str = include_str!("../../../LICENSE");
const FONT_LICENSE: &str = include_str!("../../../crates/ui/assets/fonts/Geist-OFL.txt");

/// The notices plus the licence texts they refer to, as one plain-text file.
fn notices_text() -> String {
    format!(
        "Seiton {VERSION}\n\n{NOTICES}\n\n\
         ---------------------------------------------------------------------------\n\
         Geist fonts: SIL Open Font License 1.1\n\n{FONT_LICENSE}\n\n\
         ---------------------------------------------------------------------------\n\
         Seiton: GNU General Public License v3.0 or later\n\n{LICENSE}"
    )
}

impl Shell {
    pub(crate) fn about_section(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let data_dir = self.state.read(cx).services.dirs.root().to_path_buf();
        let shown_dir = data_dir.display().to_string();
        settings_card(theme)
            .child(setting_row(
                theme,
                &format!("Seiton {VERSION}"),
                "A lightweight, offline-first anime tracker for AniList.",
                btn_ghost(theme, "Source code")
                    .id("about-source")
                    .on_click(cx.listener(|_, _, _, cx| cx.open_url(SOURCE_URL)))
                    .into_any_element(),
            ))
            .child(setting_row(
                theme,
                "Licence",
                "GPL-3.0-or-later. Features follow Taiga, matching is ported from Seanime, the \
                 look comes from Zeron.",
                btn_ghost(theme, "Third-party notices")
                    .id("about-notices")
                    .on_click(cx.listener(|this, _, _, cx| this.open_notices(cx)))
                    .into_any_element(),
            ))
            .child(setting_row(
                theme,
                "Data folder",
                &shown_dir,
                btn_ghost(theme, "Open")
                    .id("about-data")
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&data_dir)))
                    .into_any_element(),
            ))
            .child(div().h(px(4.0)))
    }

    /// Write the notices next to the data and open them in the system text viewer.
    fn open_notices(&mut self, cx: &mut Context<Self>) {
        let path = self
            .state
            .read(cx)
            .services
            .dirs
            .root()
            .join("THIRD_PARTY_NOTICES.txt");
        match std::fs::write(&path, notices_text()) {
            Ok(()) => cx.open_with_system(&path),
            Err(e) => self.state.update(cx, |s, cx| {
                s.flash(format!("Could not write {}: {e}", path.display()), true);
                cx.notify();
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn notices_cover_every_bundled_licence() {
        let text = super::notices_text();
        for needle in [
            "Seanime",
            "Zeron",
            "Apache",
            "SIL OPEN FONT LICENSE",
            "Solar",
            "GNU GENERAL PUBLIC LICENSE",
            "crates are linked",
        ] {
            assert!(
                text.to_uppercase().contains(&needle.to_uppercase()),
                "{needle}"
            );
        }
    }
}
