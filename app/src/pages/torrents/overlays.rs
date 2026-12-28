//! Torrent overlays: the row menu and the "Remove with files" confirmation, and the overlay
//! dispatch that draws above every page.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, anchored, deferred, div,
    px,
};
use seiton_core::selection::title_list;
use seiton_ui::button::{btn_danger, btn_ghost};
use seiton_ui::dialog::{dialog_body, dialog_card, dialog_title, modal};
use seiton_ui::frost::frosted;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{menu_row, menu_row_danger, menu_separator, popover_card};
use seiton_ui::theme::{Theme, layout};

use super::rows::{Action, Row};
use super::{PageEvent, TorrentsPage};
use crate::pages::releases::open_web_url;

/// Titles named in the confirmation before the rest is counted.
const NAMED: usize = 5;

impl TorrentsPage {
    /// The right-click menu of the selected rows, or of one row.
    fn render_row_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (ids, position) = self.ui.menu.clone()?;
        let theme = Theme::of(cx).clone();
        let views = self.views(cx);
        let rows: Vec<_> = views
            .iter()
            .map(|v| &v.row)
            .filter(|r| ids.contains(&r.id))
            .collect();
        let first = *rows.first()?;
        let known = first
            .media_id
            .filter(|id| rows.len() == 1 && self.state.read(cx).anime(*id).is_some());
        let page = torrent_page_link(&rows).map(str::to_owned);
        let glyph = |i: Icon| icon(i).size(px(14.0)).text_color(theme.text_muted);

        let mut card = popover_card(&theme).w(px(220.0));
        if let Some(id) = known {
            card = card.child(
                menu_row(&theme, false)
                    .id("tor-m-anime")
                    .child(glyph(Icon::Info))
                    .child("Open anime")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ui.menu = None;
                        cx.emit(PageEvent::OpenDetails(id));
                        cx.notify();
                    })),
            );
        }
        if let Some(url) = page {
            card = card.child(
                menu_row(&theme, false)
                    .id("tor-m-page")
                    .child(glyph(Icon::Link))
                    .child("Torrent page")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ui.menu = None;
                        open_web_url(&url, cx);
                        cx.notify();
                    })),
            );
        }
        let of = ids.clone();
        card = card.child(
            menu_row(&theme, false)
                .id("tor-m-folder")
                .child(glyph(Icon::Folder))
                .child("Open folder")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.ui.menu = None;
                    this.open_folders(&of, cx);
                    cx.notify();
                })),
        );
        let can = |a: Action| rows.iter().any(|r| r.takes(a));
        let states = [
            Action::Retry,
            Action::Start,
            Action::Pause,
            Action::Resume,
            Action::Stop,
        ];
        let removals = [Action::Remove, Action::RemoveWithFiles];
        for action in states.into_iter().chain(removals).filter(|a| can(*a)) {
            let removes = removals.contains(&action);
            if action == Action::Remove {
                card = card.child(menu_separator());
            }
            let row = if removes {
                menu_row_danger(&theme)
                    .child(icon(action.icon()).size(px(14.0)).text_color(theme.danger))
            } else {
                menu_row(&theme, false).child(glyph(action.icon()))
            };
            let ids = ids.clone();
            card = card.child(
                row.id(SharedString::from(format!("tor-m-{action:?}")))
                    .child(action.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ui.menu = None;
                        this.choose(ids.clone(), action, cx);
                    })),
            );
        }
        Some(
            deferred(
                anchored()
                    .position(position)
                    .snap_to_window_with_margin(px(8.0))
                    .child(
                        div()
                            .id("tor-menu")
                            .occlude()
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.ui.menu = None;
                                cx.notify();
                            }))
                            .child(seiton_ui::motion::menu_in(
                                "tor-menu-in",
                                div().child(frosted(layout::CARD_RADIUS, card)),
                            )),
                    ),
            )
            .priority(1)
            .into_any_element(),
        )
    }

    /// Menus and dialogs of the Torrents page, plus the "Find torrents" drawer.
    pub(crate) fn render_torrent_overlays(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut out: Vec<AnyElement> = Vec::new();
        out.extend(self.render_row_menu(cx));
        out.extend(self.render_find_drawer(window, cx));
        out.extend(self.render_confirm(window, cx));
        (!out.is_empty()).then(|| div().children(out).into_any_element())
    }

    /// "Remove with files": they do not come back.
    fn render_confirm(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let ids = self.ui.confirm.clone()?;
        let theme = Theme::of(cx).clone();
        let views = self.views(cx);
        let of = views
            .iter()
            .filter(|v| ids.contains(&v.row.id) && v.row.takes(Action::RemoveWithFiles));
        let names: Vec<String> = of.map(|v| v.name()).collect();
        if names.is_empty() {
            self.ui.confirm = None;
            return None;
        }
        let title = match names.len() {
            1 => "Delete this torrent and its files?".to_string(),
            n => format!("Delete {n} torrents and their files?"),
        };
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.ui.confirm = None;
            cx.notify();
        };
        let card = dialog_card(&theme)
            .id("tor-confirm")
            .on_mouse_down_out(cx.listener(move |this, _, _, cx| close(this, cx)))
            .child(dialog_title(&theme, title))
            .child(dialog_body(&theme, title_list(&names, NAMED)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(layout::SPACE_SM))
                    .child(
                        btn_ghost(&theme, "Cancel")
                            .id("tor-confirm-cancel")
                            .on_click(cx.listener(move |this, _, _, cx| close(this, cx))),
                    )
                    .child(btn_danger(&theme, "Delete").id("tor-confirm-ok").on_click(
                        cx.listener(move |this, _, _, cx| {
                            close(this, cx);
                            this.act(&ids, Action::RemoveWithFiles, cx);
                        }),
                    )),
            );
        Some(modal(
            "tor-confirm-modal",
            window.viewport_size(),
            div().child(card),
        ))
    }
}

/// The torrent's own page, only when the menu is for a single row that has one.
fn torrent_page_link<'a>(rows: &[&'a Row]) -> Option<&'a str> {
    match rows {
        [row] => row.link.as_deref(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::torrents::rows::Group;
    use seiton_torrent::ClientKind;

    fn row(id: i64, link: Option<&str>) -> Row {
        Row {
            id,
            ids: vec![id],
            group: Group::Downloading,
            media_id: None,
            episodes: None,
            release: String::new(),
            link: link.map(str::to_owned),
            client: ClientKind::Builtin,
            queued: false,
            error: None,
            destination: None,
            transfer: None,
        }
    }

    #[test]
    fn torrent_page_item_is_only_for_one_row_with_a_link() {
        let with = row(1, Some("https://nyaa.si/view/123"));
        let without = row(2, None);
        assert_eq!(
            torrent_page_link(&[&with]),
            Some("https://nyaa.si/view/123")
        );
        assert_eq!(torrent_page_link(&[&without]), None);
        assert_eq!(torrent_page_link(&[&with, &without]), None);
        assert_eq!(torrent_page_link(&[]), None);
    }
}
