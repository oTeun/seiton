//! Settings > Import (SHELL-14): pick a Taiga folder, preview what would change, import.

use gpui::{
    Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, PathPromptOptions,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use seiton_ui::badge::notice_chip;
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use super::section_title;
use super::settings::{setting_row, settings_card};
use crate::shell::Shell;
use crate::system::ImportStatus;

fn lines(theme: &Theme, lines: Vec<String>) -> Div {
    div()
        .px(px(16.0))
        .py(px(10.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.text_muted)
        .children(
            lines
                .into_iter()
                .map(|l| div().child(SharedString::from(l))),
        )
}

impl Shell {
    fn pick_taiga_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Import Taiga data".into()),
        });
        let state = self.state.clone();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            if let Some(folder) = paths.into_iter().next() {
                cx.update(|cx| crate::system::preview_import(&state, folder, cx));
            }
        })
        .detach();
    }

    pub(crate) fn settings_import(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let status = cx
            .try_global::<crate::system::SystemState>()
            .map(|g| g.import.clone())
            .unwrap_or_default();
        let choose = btn_ghost(theme, "Choose Taiga folder...")
            .id("import-choose")
            .on_click(cx.listener(|this, _, _, cx| this.pick_taiga_folder(cx)))
            .into_any_element();
        let mut card = settings_card(theme).child(setting_row(
            theme,
            "Import from Taiga",
            "Your list, unsent changes, watch history, library folders and settings. Pick \
             Taiga's data folder (or the Taiga folder that contains it).",
            choose,
        ));
        card = match status {
            ImportStatus::Idle => card,
            ImportStatus::Reading => card.child(lines(theme, vec!["Reading...".into()])),
            ImportStatus::Importing => card.child(lines(theme, vec!["Importing...".into()])),
            ImportStatus::Failed(e) => {
                card.child(div().p(px(12.0)).child(notice_chip(theme, false, e)))
            }
            ImportStatus::Done(summary) => card.child(lines(theme, summary)).child(
                div().px(px(16.0)).pb(px(10.0)).child(
                    btn_ghost(theme, "Done")
                        .id("import-done")
                        .on_click(cx.listener(|_, _, _, cx| crate::system::reset_import(cx))),
                ),
            ),
            ImportStatus::Preview(p) => {
                let mut l = vec![format!("Folder: {}", p.data.root.display())];
                match &p.data.user {
                    Some(u) => l.push(format!(
                        "AniList list of {u}: {} entries",
                        p.data.list.len()
                    )),
                    None => l.push("No AniList list found (settings only).".into()),
                }
                l.push(format!(
                    "Will add or update {} entries and remove {}; {} are up to date and {} are newer in Seiton.",
                    p.plan.edits.len(),
                    p.plan.removals.len(),
                    p.plan.unchanged,
                    p.plan.kept_newer
                ));
                l.push(format!(
                    "{} history items, {} cached titles.",
                    p.data.history.items.len(),
                    p.data.anime.len()
                ));
                if let Some(s) = &p.data.settings {
                    l.push(format!(
                        "Settings: {} library folders and application options.",
                        s.library_folders.len()
                    ));
                }
                l.push(
                    "Changed entries are queued and sent to AniList like any other edit.".into(),
                );
                l.extend(p.data.warnings.iter().cloned());
                card.child(lines(theme, l)).child(
                    div()
                        .px(px(16.0))
                        .pb(px(10.0))
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap(px(8.0))
                        .child(
                            btn_ghost(theme, "Cancel").id("import-cancel").on_click(
                                cx.listener(|_, _, _, cx| crate::system::reset_import(cx)),
                            ),
                        )
                        .child(btn_primary(theme, "Import").id("import-run").on_click(
                            cx.listener(|this, _, _, cx| {
                                let state = this.state.clone();
                                crate::system::run_import(&state, cx);
                            }),
                        )),
                )
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(section_title(theme, "Import"))
            .child(card)
    }
}
