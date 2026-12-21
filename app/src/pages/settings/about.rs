//! Settings > About (SHELL-11): version, licence, data folder and the third-party notices (UI-15).
//! The notices are embedded in the binary so they are available offline and in a bare exe.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px, relative,
};
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::theme::{Theme, layout};

use super::SettingsView;
use super::kit::Section;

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

impl SettingsView {
    pub(super) fn settings_about(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Vec<Section> {
        let data_dir = self.state.read(cx).services.dirs.root().to_path_buf();
        let shown_dir = data_dir.display().to_string();
        let (update_hint, update_control) = self.update_row(theme, cx);
        let about = Section::new("Seiton")
            .keywords("version licence license check for updates release")
            .row(
                theme,
                "Version",
                VERSION,
                btn_ghost(theme, "Source code")
                    .id("about-source")
                    .on_click(cx.listener(|_, _, _, cx| cx.open_url(SOURCE_URL)))
                    .into_any_element(),
            )
            .row(
                theme,
                "License",
                "GNU GPL v3 \u{b7} Inspired by Taiga, Seanime, and Zeron.",
                btn_ghost(theme, "Third-party notices")
                    .id("about-notices")
                    .on_click(cx.listener(|this, _, _, cx| this.open_notices(cx)))
                    .into_any_element(),
            )
            .row(theme, "Updates", &update_hint, update_control)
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

    /// SHELL-12 / #362: check, download+verify with progress, and apply updates.
    fn update_row(&mut self, theme: &Theme, cx: &mut Context<Self>) -> (String, AnyElement) {
        use crate::system::{SystemState, UpdateStatus};
        let status = cx
            .try_global::<SystemState>()
            .map(|g| g.update.clone())
            .unwrap_or_default();
        let hint = match &status {
            UpdateStatus::Unknown => String::new(),
            UpdateStatus::Checking => "Checking\u{2026}".to_string(),
            UpdateStatus::UpToDate => format!("Seiton {VERSION} is the latest release."),
            UpdateStatus::Available(r) => format!(
                "Seiton {} is available{}.",
                r.version,
                if r.prerelease { " (pre-release)" } else { "" }
            ),
            UpdateStatus::Downloading {
                release,
                downloaded,
                total,
            } => match total.filter(|&t| t > 0) {
                Some(t) => {
                    let pct = ((*downloaded as f64 / t as f64) * 100.0).clamp(0.0, 100.0);
                    format!(
                        "Downloading Seiton {} ({:.1} / {:.1} MB, {:.0}%)\u{2026}",
                        release.version,
                        *downloaded as f64 / 1_048_576.0,
                        t as f64 / 1_048_576.0,
                        pct,
                    )
                }
                None => format!(
                    "Downloading Seiton {} ({:.1} MB)\u{2026}",
                    release.version,
                    *downloaded as f64 / 1_048_576.0,
                ),
            },
            UpdateStatus::ReadyToInstall { release, .. } => {
                format!(
                    "Seiton {} is verified and ready to install.",
                    release.version
                )
            }
            UpdateStatus::Applying(v) => format!("Installing Seiton {v}\u{2026}"),
            UpdateStatus::Failed(e) => format!("Could not update: {e}"),
        };
        let control = match status {
            UpdateStatus::Available(r) if crate::system::can_self_update(&r) => {
                let version = r.version.clone();
                let url = r.url.clone();
                let rel = r.clone();
                let mut row = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(layout::SPACE_SM));
                if !url.is_empty() {
                    row = row.child(
                        btn_ghost(theme, "Release page")
                            .id("about-release")
                            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
                    );
                }
                row.child(
                    btn_primary(theme, format!("Update to {version}"))
                        .id("about-install-update")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let state = this.state.clone();
                            crate::system::download_update(&state, rel.clone(), true, cx);
                        })),
                )
                .into_any_element()
            }
            UpdateStatus::Available(r) if !r.url.is_empty() => {
                let url = r.url.clone();
                btn_ghost(theme, "Open release page")
                    .id("about-release")
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
                    .into_any_element()
            }
            UpdateStatus::Downloading {
                downloaded, total, ..
            } => {
                let frac = total
                    .filter(|&t| t > 0)
                    .map_or(0.0, |t| (downloaded as f32 / t as f32).clamp(0.0, 1.0));
                div()
                    .w(px(160.0))
                    .h(px(6.0))
                    .rounded_full()
                    .bg(theme.border_strong)
                    .child(
                        div()
                            .h_full()
                            .w(relative(frac))
                            .rounded_full()
                            .bg(theme.accent),
                    )
                    .into_any_element()
            }
            UpdateStatus::ReadyToInstall {
                release,
                path,
                kind,
            } => {
                let version = release.version.clone();
                btn_primary(theme, "Restart to update")
                    .id("about-restart-update")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let state = this.state.clone();
                        crate::system::apply_downloaded_update(
                            &state,
                            version.clone(),
                            kind,
                            path.clone(),
                            cx,
                        );
                    }))
                    .into_any_element()
            }
            UpdateStatus::Applying(_) => div().into_any_element(),
            _ => btn_ghost(theme, "Check for updates")
                .id("about-check-updates")
                .on_click(cx.listener(|this, _, _, cx| {
                    let state = this.state.clone();
                    crate::system::check_for_updates(&state, true, cx);
                }))
                .into_any_element(),
        };
        (hint, control)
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
                s.flash(format!("Could not open third-party notices: {e}"), true);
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
