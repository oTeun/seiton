//! Settings > Anime List: click actions (SET-APP-03 / LIST-15), what rows show (SET-APP-04)
//! and the external links editor (SET-APP-06).

use gpui::{
    Context, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, px,
};
use gpui_base::input::Textarea;
use seiton_store::settings::ListAction;
use seiton_ui::button::btn_ghost;
use seiton_ui::theme::{Theme, hairline, ink, layout};
use seiton_ui::typography::ui_size;

use super::kit::{Section, card_actions, card_hint};
use crate::shell::Shell;

impl Shell {
    pub(super) fn settings_list(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Vec<Section> {
        let s = self.state.read(cx).settings.clone();
        let list = s.list.clone();
        let options = ListAction::ALL.map(|a| (a, a.label()));
        let double = self.choice(
            theme,
            "list-double-click",
            &options,
            list.double_click,
            |s, v| s.list.double_click = v,
            cx,
        );
        let middle = self.choice(
            theme,
            "list-middle-click",
            &options,
            list.middle_click,
            |s, v| s.list.middle_click = v,
            cx,
        );
        let actions = Section::new("Click actions")
            .row(
                theme,
                "Double click",
                "What double-clicking an entry in the list does.",
                double,
            )
            .row(
                theme,
                "Middle click",
                "What middle-clicking an entry in the list does.",
                middle,
            );

        let display = Section::new("List display")
            .keywords("highlight progress")
            .row(
                theme,
                "Highlight available episodes",
                "Rows whose next episode is in the library are highlighted.",
                self.lib_toggle(
                    theme,
                    "lib-highlight",
                    s.library.highlight_available,
                    |s, v| s.library.highlight_available = v,
                    cx,
                ),
            )
            .row(
                theme,
                "List them first",
                "Float highlighted rows to the top of the list.",
                self.lib_toggle(
                    theme,
                    "lib-float",
                    s.library.float_available,
                    |s, v| s.library.float_available = v,
                    cx,
                ),
            )
            .row(
                theme,
                "Show episodes in the library",
                "Progress bars mark the episodes you have.",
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
                "Show aired episodes",
                "Progress bars show how far a current anime has aired.",
                self.lib_toggle(
                    theme,
                    "lib-progress-aired",
                    s.library.progress_aired,
                    |s, v| s.library.progress_aired = v,
                    cx,
                ),
            );

        let editor = div()
            .mx(px(16.0))
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(hairline(0.08))
            .bg(ink(0.04))
            .text_size(ui_size(layout::TEXT_FIELD))
            .text_color(theme.text)
            .child(Textarea::new(&self.pages.list.links));
        let links = Section::new("External links")
            .keywords("url menu")
            .row_el(
                "External links Name|URL",
                card_hint(
                    theme,
                    "One link per line as Name|URL; a line with only - adds a separator. \
                     The links appear in the list's More menu and the anime menu.",
                ),
            )
            .child(editor)
            .child(
                card_actions()
                    .child(
                        btn_ghost(theme, "Reset to defaults")
                            .id("links-reset")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let text = seiton_core::links::DEFAULT_EXTERNAL_LINKS;
                                this.pages.list.sync_links(text, window, cx);
                                this.update_settings(cx, |s| s.list.external_links = text.into());
                            })),
                    )
                    .child(
                        btn_ghost(theme, "Save")
                            .id("links-save")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let text = this.pages.list.links.read(cx).value().to_string();
                                let n = seiton_core::links::parse_external_links(&text)
                                    .iter()
                                    .filter(|l| {
                                        matches!(l, seiton_core::links::ExternalLink::Link { .. })
                                    })
                                    .count();
                                this.update_settings(cx, |s| s.list.external_links = text);
                                this.state.update(cx, |s, cx| {
                                    s.flash(format!("External links saved ({n})."), false);
                                    cx.notify();
                                });
                            })),
                    ),
            );

        vec![actions, display, links]
    }
}
