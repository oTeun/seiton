//! Placeholder pages (M0): a title, an empty state or a little demo content so
//! the shell looks real. Real pages arrive in M3.

use gpui::{
    AnyElement, Context, Div, ElementId, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use seiton_ui::badge::notice_chip;
use seiton_ui::button::{btn_danger, btn_ghost, btn_primary};
use seiton_ui::dialog::{dialog_body, dialog_card, dialog_title, modal, text_tooltip};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::search_field;
use seiton_ui::menu::{float, menu_heading, popover_card, select_row, select_trigger};
use seiton_ui::poster::poster;
use seiton_ui::tabs::{tab, tab_bar};
use seiton_ui::theme::{Theme, hairline, ink, layout};
use seiton_ui::toggle::toggle_switch;

use crate::demo::{self, Entry};
use crate::nav::{ListStatus, Page};
use crate::shell::Shell;
use crate::state::ListView;

const TITLE_LANGUAGES: [&str; 3] = ["Romaji", "English", "Native"];

/// Icon, headline and hint for a page with nothing to show yet.
fn empty_state(theme: &Theme, glyph: Icon, title: &str, hint: &str) -> Div {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .py(px(48.0))
        .child(
            div()
                .size(px(44.0))
                .rounded_full()
                .bg(ink(0.05))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(glyph).size(px(20.0)).text_color(theme.text_faint)),
        )
        .child(
            div()
                .text_size(px(layout::TEXT_TITLE))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(SharedString::from(title.to_string())),
        )
        .child(
            div()
                .max_w(px(360.0))
                .text_size(px(layout::TEXT_BODY))
                .text_color(theme.text_muted)
                .child(SharedString::from(hint.to_string())),
        )
}

/// A poster card: 2:3 poster, title, progress line.
fn card(theme: &Theme, index: usize, entry: &Entry) -> Div {
    div()
        .w(px(132.0))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(poster(
            theme,
            ElementId::from(SharedString::from(format!("poster-{index}"))),
            None,
            132.0,
        ))
        .child(
            div()
                .text_size(px(layout::TEXT_BODY))
                .line_height(px(17.0))
                .max_h(px(34.0))
                .overflow_hidden()
                .child(entry.title),
        )
        .child(
            div()
                .text_size(px(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .child(format!("{} / {}", entry.progress, entry.total)),
        )
}

/// One table row of the Anime List table view.
fn table_row(theme: &Theme, entry: &Entry) -> Div {
    let fraction = if entry.total == 0 {
        0.0
    } else {
        entry.progress as f32 / entry.total as f32
    };
    div()
        .h(px(40.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(16.0))
        .px(px(12.0))
        .border_b_1()
        .border_color(hairline(0.06))
        .text_size(px(layout::TEXT_BODY))
        .child(div().flex_1().truncate().child(entry.title))
        .child(
            div()
                .w(px(56.0))
                .text_color(theme.text_muted)
                .child(entry.format),
        )
        .child(
            div()
                .w(px(140.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .h(px(4.0))
                        .rounded_full()
                        .bg(ink(0.08))
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(fraction))
                                .rounded_full()
                                .bg(theme.accent_strong),
                        ),
                )
                .child(
                    div()
                        .w(px(48.0))
                        .text_size(px(layout::TEXT_SMALL))
                        .text_color(theme.text_muted)
                        .child(format!("{}/{}", entry.progress, entry.total)),
                ),
        )
        .child(
            div()
                .w(px(32.0))
                .text_color(theme.text_muted)
                .child(entry.score.map_or("-".to_string(), |s| s.to_string())),
        )
}

impl Shell {
    /// Title row plus the body for the current page.
    pub(crate) fn render_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let page = self.state.read(cx).page();
        let (subtitle, body) = match page {
            Page::Home => ("Welcome back", self.home_body(&theme)),
            Page::AnimeList(status) => ("Your AniList entries", self.list_body(&theme, status, cx)),
            Page::Schedule => (
                "Upcoming episodes",
                empty_state(
                    &theme,
                    Icon::Calendar,
                    "No schedule yet",
                    "Airing times for the shows on your list will appear here.",
                ),
            ),
            Page::Search => ("Find anime on AniList", self.search_body(&theme, cx)),
            Page::History => (
                "Recent changes and queued updates",
                self.history_body(&theme, cx),
            ),
            Page::Library => (
                "Local files",
                empty_state(
                    &theme,
                    Icon::Folder,
                    "No library folders",
                    "Add a folder in Settings and Seiton will match episodes to your list.",
                ),
            ),
            Page::Settings => ("Preferences", self.settings_body(&theme, cx)),
        };
        let header = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .px(px(24.0))
            .pt(px(20.0))
            .pb(px(12.0))
            .child(
                div()
                    .text_size(px(layout::TEXT_PAGE_TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(page.title()),
            )
            .child(
                div()
                    .text_size(px(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child(subtitle),
            );
        let scroll = seiton_ui::scroll::scroll_column(
            "page-scroll",
            &self.scroll,
            body.px(px(24.0)).pb(px(24.0)),
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().child(scroll))
            .into_any_element()
    }

    fn home_body(&self, theme: &Theme) -> Div {
        let watching: Vec<_> = demo::entries(ListStatus::Watching).collect();
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(menu_heading(theme, "Continue watching"))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(16.0))
                    .children(watching.iter().enumerate().map(|(i, e)| card(theme, i, e))),
            )
    }

    fn list_body(&mut self, theme: &Theme, status: ListStatus, cx: &mut Context<Self>) -> Div {
        let view = self.state.read(cx).list_view;
        let entries: Vec<&Entry> = demo::entries(status).collect();
        let switcher = tab_bar()
            .child(
                tab(theme, "Cards", view == ListView::Cards)
                    .id("view-cards")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |s, cx| s.set_list_view(ListView::Cards, cx))
                    })),
            )
            .child(
                tab(theme, "Table", view == ListView::Table)
                    .id("view-table")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |s, cx| s.set_list_view(ListView::Table, cx))
                    })),
            );
        let content = if entries.is_empty() {
            empty_state(
                theme,
                Icon::List,
                "Nothing here",
                "Entries with this status will appear here.",
            )
        } else if view == ListView::Cards {
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(16.0))
                .children(entries.iter().enumerate().map(|(i, e)| card(theme, i, e)))
        } else {
            div()
                .flex()
                .flex_col()
                .children(entries.iter().map(|e| table_row(theme, e)))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(switcher)
            .child(content)
    }

    fn search_body(&self, theme: &Theme, _cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .max_w(px(420.0))
                    .child(search_field(theme, &self.search)),
            )
            .child(empty_state(
                theme,
                Icon::Search,
                "Search AniList",
                "Type a title and press Enter. Cached results work offline.",
            ))
    }

    fn history_body(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let queued = self.state.read(cx).queue_len;
        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .when(queued > 0, |el| {
                el.child(notice_chip(
                    theme,
                    true,
                    format!("{queued} updates are waiting to sync to AniList."),
                ))
            })
            .child(empty_state(
                theme,
                Icon::History,
                "No history yet",
                "Every change you make is recorded here.",
            ))
    }

    /// Settings doubles as the M0 gallery of interactive recipes: toggle,
    /// select, buttons, tooltip and modal.
    fn settings_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let state = self.state.read(cx);
        let (notifications, language) = (state.demo_notifications, state.demo_title_language);
        let row = |title: &str, hint: &str, control: AnyElement| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(16.0))
                .px(px(16.0))
                .py(px(12.0))
                .border_b_1()
                .border_color(hairline(0.06))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .text_size(px(layout::TEXT_BODY))
                                .child(SharedString::from(title.to_string())),
                        )
                        .child(
                            div()
                                .text_size(px(layout::TEXT_SMALL))
                                .text_color(theme.text_muted)
                                .child(SharedString::from(hint.to_string())),
                        ),
                )
                .child(control)
        };

        let toggle = toggle_switch(theme, "toggle-notifications", notifications)
            .id("notifications-switch")
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |s, cx| {
                    s.demo_notifications = !s.demo_notifications;
                    cx.notify();
                })
            }))
            .into_any_element();

        let select = div()
            .relative()
            .w(px(160.0))
            .child(
                select_trigger(theme, TITLE_LANGUAGES[language], self.select_open)
                    .id("language-select")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.select_open = !this.select_open;
                        cx.notify();
                    })),
            )
            .when(self.select_open, |el| {
                let card = popover_card(theme).w(px(160.0)).children(
                    TITLE_LANGUAGES.iter().enumerate().map(|(i, name)| {
                        select_row(theme, *name, i == language)
                            .id(ElementId::from(SharedString::from(format!("language-{i}"))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_open = false;
                                this.state.update(cx, |s, cx| {
                                    s.demo_title_language = i;
                                    cx.notify();
                                });
                            }))
                    }),
                );
                el.child(float("language-menu", card, 34.0))
            })
            .into_any_element();

        let buttons = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(btn_ghost(theme, "Ghost").id("btn-ghost"))
            .child(btn_primary(theme, "Primary").id("btn-primary"))
            .child(
                btn_danger(theme, "Remove...")
                    .id("btn-danger")
                    .tooltip(text_tooltip("Opens a confirmation dialog"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.dialog_open = true;
                        cx.notify();
                    })),
            )
            .into_any_element();

        div()
            .max_w(px(640.0))
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .child(row(
                "Notifications",
                "Show a desktop notification after each update.",
                toggle,
            ))
            .child(row(
                "Title language",
                "How anime titles are displayed.",
                select,
            ))
            .child(row(
                "Buttons",
                "Ghost, primary and danger recipes.",
                buttons,
            ))
    }

    /// The confirmation dialog demo, shown above everything when open.
    pub(crate) fn render_dialog(
        &self,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.dialog_open {
            return None;
        }
        let theme = Theme::of(cx).clone();
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.dialog_open = false;
            cx.notify();
        };
        let card = dialog_card(&theme)
            .child(dialog_title(&theme, "Remove from list?"))
            .child(dialog_body(
                &theme,
                "This is a demo dialog. Nothing will be removed.",
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        btn_ghost(&theme, "Cancel")
                            .id("dialog-cancel")
                            .on_click(cx.listener(move |this, _, _, cx| close(this, cx))),
                    )
                    .child(
                        btn_danger(&theme, "Remove")
                            .id("dialog-confirm")
                            .on_click(cx.listener(move |this, _, _, cx| close(this, cx))),
                    ),
            );
        Some(modal("dialog", window.viewport_size(), card))
    }
}
