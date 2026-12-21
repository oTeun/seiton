//! Settings > Anime List: what rows show (SET-APP-04) and the external links editor
//! (SET-APP-06). Clicks follow one rule on every page (#104), so there are no click actions.

use gpui::{
    Context, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, px,
};
use gpui_base::input::Textarea;
use seiton_ui::button::btn_ghost;
use seiton_ui::theme::{Theme, hairline, ink, layout};
use seiton_ui::typography::ui_size;

use super::SettingsView;
use super::kit::{ROW_PAD_X, Section, card_actions, card_hint};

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

        let editor = div()
            .mx(px(ROW_PAD_X))
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(layout::CONTROL_RADIUS))
            .border_1()
            .border_color(hairline(0.08))
            .bg(ink(0.04))
            .text_size(ui_size(layout::TEXT_FIELD))
            .text_color(theme.text)
            .child(Textarea::new(&self.form.links));
        let links = Section::new("External links")
            .keywords("url menu")
            .row_el(
                "External links Name|URL",
                card_hint(
                    theme,
                    "One per line: Name|URL (or - for a separator). Shown in list and anime menus.",
                ),
            )
            .child(editor)
            .child(
                card_actions().child(btn_ghost(theme, "Reset links").id("links-reset").on_click(
                    cx.listener(|this, _, window, cx| {
                        let text = seiton_core::links::DEFAULT_EXTERNAL_LINKS;
                        this.sync_links(text, window, cx);
                        this.update_settings(cx, |s| s.list.external_links = text.into());
                    }),
                )),
            );

        vec![display, links]
    }
}
