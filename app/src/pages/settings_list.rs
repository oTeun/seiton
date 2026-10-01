//! Settings: anime list click actions (SET-APP-03 / LIST-15) and the external links editor
//! (SET-APP-06).

use gpui::{
    Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_base::input::Textarea;
use seiton_store::settings::ListAction;
use seiton_ui::button::btn_ghost;
use seiton_ui::theme::{Theme, hairline, ink, layout};
use seiton_ui::typography::ui_size;

use super::section_title;
use super::settings::{setting_row, settings_card};
use crate::shell::Shell;

impl Shell {
    pub(crate) fn settings_list(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let list = self.state.read(cx).settings.list.clone();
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
        let actions = settings_card(theme)
            .child(setting_row(
                theme,
                "Double click",
                "What double-clicking an entry in the list does.",
                double,
            ))
            .child(setting_row(
                theme,
                "Middle click",
                "What middle-clicking an entry in the list does.",
                middle,
            ));

        let editor = div()
            .w_full()
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(hairline(0.08))
            .bg(ink(0.04))
            .text_size(ui_size(layout::TEXT_FIELD))
            .text_color(theme.text)
            .child(Textarea::new(&self.pages.list.links));
        let links = settings_card(theme).child(
            div()
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_muted)
                        .child(
                            "One link per line as Name|URL; a line with only - adds a separator. \
                             The links appear in the list's More menu and the anime menu.",
                        ),
                )
                .child(editor)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap(px(8.0))
                        .child(
                            btn_ghost(theme, "Reset to defaults")
                                .id("links-reset")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let text = seiton_core::links::DEFAULT_EXTERNAL_LINKS;
                                    this.pages.list.sync_links(text, window, cx);
                                    this.update_settings(cx, |s| {
                                        s.list.external_links = text.into()
                                    });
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
                                            matches!(
                                                l,
                                                seiton_core::links::ExternalLink::Link { .. }
                                            )
                                        })
                                        .count();
                                    this.update_settings(cx, |s| s.list.external_links = text);
                                    this.state.update(cx, |s, cx| {
                                        s.flash(format!("External links saved ({n})."), false);
                                        cx.notify();
                                    });
                                })),
                        ),
                ),
        );

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(section_title(theme, "Anime list"))
            .child(actions)
            .child(section_title(theme, "External links"))
            .child(links.into_any_element())
    }
}
