//! Settings > About (SHELL-11): version, licence, data folder and the third-party notices (UI-15).
//! The notices are embedded in the binary so they are available offline and in a bare exe.

use gpui::{
    Context, Div, InteractiveElement as _, IntoElement as _, StatefulInteractiveElement as _,
};
use seiton_ui::button::btn_ghost;
use seiton_ui::theme::Theme;

use super::kit::{Section, setting_row};
use crate::shell::Shell;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const SOURCE_URL: &str = "https://github.com/oTeun/seiton";
const NOTICES: &str = include_str!("../../../../THIRD_PARTY_NOTICES.md");
const LICENSE: &str = include_str!("../../../../LICENSE");
const FONT_LICENSE: &str = include_str!("../../../../crates/ui/assets/fonts/Geist-OFL.txt");
const LIBRON_LICENSE: &str = include_str!("../../../../crates/ui/assets/fonts/Libron-OFL.txt");

/// The notices plus the licence texts they refer to, as one plain-text file.
fn notices_text() -> String {
    format!(
        "Seiton {VERSION}\n\n{NOTICES}\n\n\
         ---------------------------------------------------------------------------\n\
         Geist fonts: SIL Open Font License 1.1\n\n{FONT_LICENSE}\n\n\
         ---------------------------------------------------------------------------\n\
         Libron font: SIL Open Font License 1.1\n\n{LIBRON_LICENSE}\n\n\
         ---------------------------------------------------------------------------\n\
         Seiton: GNU General Public License v3.0 or later\n\n{LICENSE}"
    )
}

impl Shell {
    pub(super) fn settings_about(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Vec<Section> {
        let data_dir = self.state.read(cx).services.dirs.root().to_path_buf();
        let shown_dir = data_dir.display().to_string();
        let update = self.update_row(theme, cx);
        let about = Section::new("Seiton")
            .keywords("version licence license")
            .row(
                theme,
                &format!("Seiton {VERSION}"),
                "A lightweight, offline-first anime tracker for AniList.",
                btn_ghost(theme, "Source code")
                    .id("about-source")
                    .on_click(cx.listener(|_, _, _, cx| cx.open_url(SOURCE_URL)))
                    .into_any_element(),
            )
            .row(
                theme,
                "Licence",
                "GPL-3.0-or-later. Features follow Taiga, matching is ported from Seanime, the \
                 look comes from Zeron.",
                btn_ghost(theme, "Third-party notices")
                    .id("about-notices")
                    .on_click(cx.listener(|this, _, _, cx| this.open_notices(cx)))
                    .into_any_element(),
            )
            .row_el("Updates check for updates release", update)
            .row(
                theme,
                "Data folder",
                &shown_dir,
                btn_ghost(theme, "Open")
                    .id("about-data")
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&data_dir)))
                    .into_any_element(),
            );
        vec![about]
    }

    /// SHELL-12: "Check for updates" and the release found, if any (never downloads).
    fn update_row(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        use crate::system::{SystemState, UpdateStatus};
        let status = cx
            .try_global::<SystemState>()
            .map(|g| g.update.clone())
            .unwrap_or_default();
        let hint = match &status {
            UpdateStatus::Unknown => "Look for a newer release on GitHub.".to_string(),
            UpdateStatus::Checking => "Checking...".to_string(),
            UpdateStatus::UpToDate => format!("Seiton {VERSION} is the latest release."),
            UpdateStatus::Available(r) => format!(
                "Seiton {} is available{}. Download it from the release page.",
                r.version,
                if r.prerelease { " (pre-release)" } else { "" }
            ),
            UpdateStatus::Failed(e) => format!("Could not check: {e}"),
        };
        let control = match status {
            UpdateStatus::Available(r) if !r.url.is_empty() => {
                let url = r.url.clone();
                btn_ghost(theme, "Open release page")
                    .id("about-release")
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
                    .into_any_element()
            }
            _ => btn_ghost(theme, "Check for updates")
                .id("about-check-updates")
                .on_click(cx.listener(|this, _, _, cx| {
                    let state = this.state.clone();
                    crate::system::check_for_updates(&state, true, cx);
                }))
                .into_any_element(),
        };
        setting_row(theme, "Updates", &hint, control)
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
