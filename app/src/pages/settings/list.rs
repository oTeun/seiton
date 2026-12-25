//! Settings > Anime List: what rows show (SET-APP-04). Clicks follow one rule on every page
//! (#104), so there are no click actions.

use gpui::Context;
use seiton_ui::theme::Theme;

use super::SettingsView;
use super::kit::Section;

impl SettingsView {
    pub(super) fn settings_list(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Vec<Section> {
        let s = self.state.read(cx).settings.clone();
        let display = Section::new("List display")
            .keywords("highlight progress")
            .row(
                theme,
                "Highlight when next episode is in library",
                "",
                self.lib_toggle(
                    theme,
                    "lib-highlight",
                    s.library.highlight_available,
                    |s, v| s.library.highlight_available = v,
                    cx,
                ),
            )
            .sub(
                theme,
                "Show available first",
                "",
                self.lib_toggle(
                    theme,
                    "lib-float",
                    s.library.float_available,
                    |s, v| s.library.float_available = v,
                    cx,
                ),
                s.library.highlight_available,
            )
            .row(
                theme,
                "Mark library episodes on progress bar",
                "",
                self.lib_toggle(
                    theme,
                    "lib-progress-avail",
                    s.library.progress_available,
                    |s, v| s.library.progress_available = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Mark aired episodes on progress bar",
                "",
                self.lib_toggle(
                    theme,
                    "lib-progress-aired",
                    s.library.progress_aired,
                    |s, v| s.library.progress_aired = v,
                    cx,
                ),
            );

        vec![display]
    }
}
