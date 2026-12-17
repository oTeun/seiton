//! Torrent overlays: the feed row and column menus, the "Why?" explain dialog, confirmation
//! modals, and the overlay dispatch that draws above every page.

use gpui::{
    AnyElement, Context, ElementId, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, anchored, deferred, div,
    prelude::FluentBuilder as _, px,
};
use seiton_torrent::automatic::Verdict;
use seiton_torrent::model::{FilterTrace, ItemState};
use seiton_torrent::service::TransferAction;
use seiton_ui::badge::{badge, badge_success};
use seiton_ui::button::{btn_danger, btn_ghost, btn_primary};
use seiton_ui::dialog::{dialog_body, dialog_card, dialog_title, modal};
use seiton_ui::frost::frosted;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{menu_row, menu_separator, popover_card};
use seiton_ui::theme::{Theme, hairline, layout};
use seiton_ui::typography::ui_size;

use super::feed::{Col, feed_columns, update_column};
use super::widgets::{caption, checkbox, clock_time};
use super::{PageEvent, TorConfirm, TorrentsPage};
use crate::state::AppState;

/// The "Why?" dialog's filter trace, worked out off the UI thread (#254).
#[derive(Clone)]
enum Trace {
    Loading,
    Failed,
    Ready(Vec<FilterTrace>),
}

/// What the "Why?" dialog shows.
#[derive(Clone)]
pub(super) struct Explain {
    /// Request id so an older trace never overwrites a newer dialog (#254).
    seq: u64,
    title: String,
    trace: Trace,
    verdict: Option<Verdict>,
    media_id: Option<seiton_core::AnimeId>,
    /// The release's group and resolution, to fill in Torrent preferences.
    group: String,
    resolution: String,
}

/// The "Why?" dialog's title and answer for a verdict (8.11.4).
fn explain_text(v: Option<&Verdict>, now: i64) -> (&'static str, String) {
    use seiton_torrent::automatic::Held;
    match v {
        None => (
            "Why?",
            "Seiton has not decided about this torrent yet.".into(),
        ),
        Some(Verdict::WillDownload) => (
            "Why will this download?",
            "A filter selected it, you have not watched or downloaded this episode, and \
             automatic downloads are on. The next check downloads it, or holds it first if you \
             wait for a better release."
                .into(),
        ),
        Some(Verdict::Selected) => (
            "Why is this selected?",
            "A filter selected it. Automatic downloads are off, so it waits for you: download it \
             from the row or the bar below the feed."
                .into(),
        ),
        Some(Verdict::Waiting(at)) => (
            "Why is this waiting?",
            format!(
                "It is the best release of this episode so far. Seiton waits until {} for a \
                 better one your filters prefer, then downloads the best.",
                clock_time(*at, now)
            ),
        ),
        Some(Verdict::Held(h)) => (
            "Why won't this download?",
            match h {
                Held::Watched => "A filter selected it, but you have already watched this episode.",
                Held::InLibrary => {
                    "A filter selected it, but this episode is already in your library."
                }
                Held::Downloading => {
                    "A filter selected it, but this episode is already downloading."
                }
                Held::InClient => "Your torrent client already has this torrent.",
                Held::Duplicate => {
                    "Another release of this episode was picked: only one release per episode \
                     downloads."
                }
            }
            .into(),
        ),
        Some(Verdict::Outranked(reason)) => (
            "Why wasn't this picked?",
            format!(
                "{reason}. Only one release per episode is picked: the one matching the most \
                 Prefer filters, then the best by your Rank filters in list order, then the one \
                 with the most seeders."
            ),
        ),
        Some(Verdict::Skipped(reason)) => (
            "Why was this skipped?",
            format!(
                "Skipped: {reason}. A Skip filter wins over Select; the list below shows each \
                 filter in order."
            ),
        ),
    }
}

impl TorrentsPage {
    /// Header context menu: show/hide feed columns, reset widths (9.1, P2).
    fn render_feed_column_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let position = self.ui.col_menu?;
        let theme = Theme::of(cx).clone();
        let visible: Vec<Col> = feed_columns(self.state.read(cx))
            .into_iter()
            .map(|(c, _)| c)
            .collect();
        let mut card = popover_card(&theme).w(px(220.0));
        for c in Col::OPTIONAL {
            let on = visible.contains(&c);
            card = card.child(
                menu_row(&theme, false)
                    .id(ElementId::from(SharedString::from(format!(
                        "tor-cm-{}",
                        c.id()
                    ))))
                    .child(checkbox(&theme, on))
                    .child(SharedString::from(c.menu_label()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |s, _| {
                            update_column(s, c, |x| x.visible = !on);
                            s.save_session();
                        });
                        cx.notify();
                    })),
            );
        }
        card = card.child(menu_separator()).child(
            menu_row(&theme, false)
                .id("tor-cm-reset")
                .child(div().w(px(16.0)))
                .child(SharedString::new_static("Reset to defaults"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ui.col_menu = None;
                    this.state.update(cx, |s, _| {
                        s.session.torrents.columns.clear();
                        s.save_session();
                    });
                    cx.notify();
                })),
        );
        Some(
            deferred(
                anchored()
                    .position(position)
                    .snap_to_window_with_margin(px(8.0))
                    .child(
                        div()
                            .id("tor-col-menu")
                            .occlude()
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.ui.col_menu = None;
                                cx.notify();
                            }))
                            .child(seiton_ui::motion::menu_in(
                                "tor-col-menu-in",
                                div().child(frosted(layout::CARD_RADIUS, card)),
                            )),
                    ),
            )
            .priority(1)
            .into_any_element(),
        )
    }

    /// The row context menu (9.5).
    fn render_feed_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (key, position) = self.ui.menu.clone()?;
        let theme = Theme::of(cx).clone();
        let row = self
            .state
            .read(cx)
            .torrent
            .rows
            .iter()
            .find(|r| r.key == key)
            .cloned()?;
        let item = |id: &str, glyph: Option<Icon>, label: &str, enabled: bool| {
            menu_row(&theme, false)
                .id(ElementId::from(SharedString::from(format!("tor-m-{id}"))))
                .when(!enabled, |el| el.opacity(0.4))
                .child(match glyph {
                    Some(g) => icon(g)
                        .size(px(14.0))
                        .text_color(theme.text_muted)
                        .into_any_element(),
                    None => div().w(px(14.0)).into_any_element(),
                })
                .child(SharedString::from(label.to_string()))
        };
        let close = |this: &mut TorrentsPage| this.ui.menu = None;
        let k = key.clone();
        let mut card = popover_card(&theme).w(px(280.0)).child(
            item("download", Some(Icon::Download), "Download torrent", true)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .on_click(cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.download_feed(std::slice::from_ref(&k), cx);
                    cx.notify();
                })),
        );
        if let Some(id) = row.media_id {
            card = card.child(
                item("info", Some(Icon::Info), "View anime information", true).on_click(
                    cx.listener(move |this, _, _, cx| {
                        close(this);
                        cx.emit(PageEvent::OpenDetails(id));
                    }),
                ),
            );
        }
        if let Some(link) = row.info_link.clone() {
            card = card.child(
                item("tinfo", None, "View torrent information", true).on_click(cx.listener(
                    move |this, _, _, cx| {
                        close(this);
                        cx.open_url(&link);
                        cx.notify();
                    },
                )),
            );
        }
        let k = key.clone();
        card = card.child(menu_separator()).child(
            item("discard", Some(Icon::Close), "Skip", true).on_click(cx.listener(
                move |this, _, _, cx| {
                    close(this);
                    this.tor_svc(cx).discard(std::slice::from_ref(&k));
                    cx.notify();
                },
            )),
        );
        if let Some(anime) = row.media_id {
            let (group, resolution) = (row.release_group.to_string(), row.resolution.clone());
            card = card
                .child(
                    item(
                        "discard-all",
                        Some(Icon::Filter),
                        "Skip all torrents for this anime",
                        true,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this);
                        this.state
                            .read(cx)
                            .torrent_job(move |svc| svc.discard_all_for_anime(anime));
                        cx.notify();
                    })),
                )
                .child(
                    item(
                        "fansub",
                        Some(Icon::Filter),
                        "Prefer this group for this anime",
                        !row.release_group.is_empty(),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this);
                        let (group, resolution) = (group.clone(), resolution.clone());
                        this.state.read(cx).torrent_job(move |svc| {
                            svc.select_fansub(anime, &group, &resolution);
                        });
                        cx.notify();
                    })),
                );
        }
        let k = key.clone();
        let title = row.parsed_title.clone();
        let title2 = row.parsed_title.clone();
        let why_label = explain_text(
            self.state.read(cx).torrent.verdicts.get(&key),
            AppState::now(),
        )
        .0;
        card = card
            .child(
                item("why", Some(Icon::Info), why_label, true).on_click(cx.listener(
                    move |this, _, _, cx| {
                        close(this);
                        this.ui.explain_seq += 1;
                        let seq = this.ui.explain_seq;
                        let s = this.state.read(cx);
                        let row = s.torrent.rows.iter().find(|r| r.key == k);
                        this.ui.explain = Some(Explain {
                            seq,
                            title: row.map(|r| r.raw_title.to_string()).unwrap_or_default(),
                            trace: Trace::Loading,
                            verdict: s.torrent.verdicts.get(&k).cloned(),
                            media_id: row.and_then(|r| r.media_id),
                            group: row.map(|r| r.release_group.to_string()).unwrap_or_default(),
                            resolution: row.map(|r| r.resolution.clone()).unwrap_or_default(),
                        });
                        this.load_trace(seq, k.clone(), cx);
                        cx.notify();
                    },
                )),
            )
            .child(menu_separator())
            .child(
                item(
                    "more",
                    Some(Icon::Search),
                    "Search for more torrents with this title",
                    !title.is_empty(),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    close(this);
                    if !title.is_empty() {
                        this.search_feed(&title, window, cx);
                    }
                    cx.notify();
                })),
            )
            .child(
                item(
                    "anilist",
                    Some(Icon::Search),
                    "Search for anime with this title",
                    !title2.is_empty(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    close(this);
                    if !title2.is_empty() {
                        cx.emit(PageEvent::SearchAniList(title2.clone()));
                    }
                    cx.notify();
                })),
            );
        let magnet = row.magnet.clone();
        let link = row.link.clone();
        card = card.child(menu_separator());
        if let Some(m) = magnet {
            card = card.child(
                item("copy-magnet", None, "Copy magnet link", true).on_click(cx.listener(
                    move |this, _, _, cx| {
                        close(this);
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(m.clone()));
                        cx.notify();
                    },
                )),
            );
        }
        if !link.is_empty() && !link.starts_with("magnet:") {
            card = card.child(item("copy-link", None, "Copy torrent link", true).on_click(
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(link.clone()));
                    cx.notify();
                }),
            ));
        }
        if let Some(id) = row.media_id {
            let group = row.release_group.to_string();
            let res = row.resolution.clone();
            card = card.child(menu_separator()).child(
                item("prefs", Some(Icon::Filter), "Torrent preferences...", true).on_click(
                    cx.listener(move |this, _, window, cx| {
                        close(this);
                        let seed = super::prefs::PrefsSeed {
                            group: group.clone(),
                            resolution: res.clone(),
                            always: false,
                        };
                        this.open_torrent_prefs(id, Some(seed), window, cx);
                    }),
                ),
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

    /// Work out the "Why?" dialog's filter trace off the UI thread (#254). It is dropped when
    /// the dialog closed or another one opened by then.
    fn load_trace(&mut self, seq: u64, key: String, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let feed = state.torrent.feed.clone();
        let trace = state.torrent_job(move |svc| svc.explain(&feed, &key));
        cx.spawn(async move |this, cx| {
            // A dropped job (closed channel) failed as well; only an empty trace means no match.
            let trace = match trace.recv().await {
                Ok(Some(t)) => Trace::Ready(t),
                _ => Trace::Failed,
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(e) = this.ui.explain.as_mut().filter(|e| e.seq == seq) {
                    e.trace = trace;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Menus and dialogs of the torrent pages, plus the "Find torrents" drawer.
    pub(crate) fn render_torrent_overlays(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut out: Vec<AnyElement> = Vec::new();
        out.extend(self.render_feed_menu(cx));
        out.extend(self.render_feed_column_menu(cx));
        out.extend(self.render_explain(window, cx));
        out.extend(self.render_filter_editor(window, cx));
        out.extend(self.render_prefs_dialog(window, cx));
        out.extend(self.render_find_drawer(window, cx));
        out.extend(self.render_tor_confirm(window, cx));
        if out.is_empty() {
            None
        } else {
            Some(div().children(out).into_any_element())
        }
    }

    fn render_explain(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Explain {
            title,
            trace,
            verdict,
            media_id,
            group,
            resolution,
            ..
        } = self.ui.explain.clone()?;
        let theme = Theme::of(cx).clone();
        let (heading, answer) = explain_text(verdict.as_ref(), AppState::now());
        let mut rows = div().flex().flex_col().gap(px(4.0));
        let (note, trace) = match trace {
            Trace::Loading => (Some("Checking the filters..."), Vec::new()),
            Trace::Failed => (Some("Could not check the filters."), Vec::new()),
            Trace::Ready(t) if t.is_empty() => (Some("No filter matched this item."), t),
            Trace::Ready(t) => (None, t),
        };
        rows = rows.children(note.map(|n| dialog_body(&theme, n)));
        for t in trace {
            rows = rows.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .py(px(4.0))
                    .border_b_1()
                    .border_color(hairline(0.06))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .child(if t.matched {
                                badge_success(&theme, "Matched")
                            } else {
                                badge(&theme, "No match")
                            })
                            .child(SharedString::from(t.filter_name.clone()))
                            .child(div().flex_1())
                            .child(caption(&theme, item_state_label(t.resulting_state))),
                    )
                    .when(!t.note.is_empty(), |el| {
                        el.child(caption(&theme, t.note.clone()))
                    }),
            );
        }
        let card = dialog_card(&theme)
            .w(px(560.0))
            .id("tor-explain")
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.ui.explain = None;
                cx.notify();
            }))
            .child(dialog_title(&theme, heading))
            .child(caption(&theme, title))
            .child(dialog_body(&theme, answer))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Filters, top to bottom"),
            )
            .child(
                div()
                    .id("tor-explain-scroll")
                    .max_h(px(420.0))
                    .overflow_y_scroll()
                    .child(rows),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(layout::SPACE_SM))
                    .when_some(media_id, |el, id| {
                        el.child(
                            btn_ghost(&theme, "Torrent preferences...")
                                .id("tor-explain-prefs")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.ui.explain = None;
                                    let seed = super::prefs::PrefsSeed {
                                        group: group.clone(),
                                        resolution: resolution.clone(),
                                        always: false,
                                    };
                                    this.open_torrent_prefs(id, Some(seed), window, cx);
                                })),
                        )
                    })
                    .child(
                        btn_primary(&theme, "Close")
                            .id("tor-explain-close")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ui.explain = None;
                                cx.notify();
                            })),
                    ),
            );
        Some(modal(
            "tor-explain-modal",
            window.viewport_size(),
            div().child(card),
        ))
    }

    fn render_tor_confirm(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let confirm = self.ui.confirm.clone()?;
        let theme = Theme::of(cx).clone();
        let (title, body, action) = match &confirm {
            TorConfirm::ClearArchive => (
                "Clear the torrent archive?",
                "Downloaded and discarded torrents may show up again in the feed.",
                "Clear",
            ),
            TorConfirm::ResetFilters => (
                "Reset Torrent Filters",
                "Are you sure you want to reset the filters? All custom filters will be lost.",
                "Reset",
            ),
            TorConfirm::RemoveTransfer(_) => (
                "Remove this torrent from the client?",
                "Downloaded files are kept.",
                "Remove",
            ),
        };
        let card =
            dialog_card(&theme)
                .id("tor-confirm")
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.ui.confirm = None;
                    cx.notify();
                }))
                .child(dialog_title(&theme, title))
                .child(dialog_body(&theme, body))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap(px(8.0))
                        .child(
                            btn_ghost(&theme, "Cancel")
                                .id("tor-confirm-cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ui.confirm = None;
                                    cx.notify();
                                })),
                        )
                        .child(btn_danger(&theme, action).id("tor-confirm-ok").on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.ui.confirm = None;
                                let svc = this.tor_svc(cx);
                                match confirm.clone() {
                                    TorConfirm::ClearArchive => svc.archive_clear(),
                                    TorConfirm::ResetFilters => {
                                        this.tor_filters_save(
                                            seiton_torrent::filter::default_filters(),
                                            cx,
                                        );
                                    }
                                    TorConfirm::RemoveTransfer(hash) => {
                                        this.transfer_action(hash, TransferAction::Remove, cx);
                                    }
                                }
                                cx.notify();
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

fn item_state_label(s: ItemState) -> &'static str {
    match s {
        ItemState::Blank => "",
        ItemState::Selected => "Selected",
        ItemState::DiscardedNormal => "Skipped",
        ItemState::DiscardedInactive => "Skipped (dimmed)",
        ItemState::DiscardedHidden => "Skipped (hidden)",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_verdict_explains_itself() {
        use seiton_torrent::automatic::Held;
        let verdicts = [
            Verdict::WillDownload,
            Verdict::Selected,
            Verdict::Waiting(0),
            Verdict::Held(Held::Watched),
            Verdict::Held(Held::Duplicate),
            Verdict::Outranked("Ranked lower: Prefer high-resolution files".into()),
            Verdict::Skipped("Dropped".into()),
        ];
        for v in &verdicts {
            let (title, answer) = explain_text(Some(v), 0);
            assert!(title.starts_with("Why"), "{title}");
            assert!(answer.ends_with('.'), "{answer}");
        }
        assert!(explain_text(verdicts.last(), 0).1.contains("Dropped"));
    }
}
