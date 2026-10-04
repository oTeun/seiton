//! Home dashboard (NAV-10, NP-11): a greeting with the sync state, an "Up next" hero for the
//! Watching entry changed last, Continue watching as one scrolling shelf, and recently completed.
//! Renders offline from the store. Airing times live on the Schedule page.

use seiton_ui::typography::ui_size;
use std::cmp::Reverse;
use std::collections::HashSet;
use std::sync::Arc;

use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, InteractiveElement as _, IntoElement as _,
    MouseButton, MouseDownEvent, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, div, prelude::FluentBuilder as _, px,
};
use seiton_core::format::format_relative_time;
use seiton_core::{AnimeId, ListGroup, ListStatus};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::{Theme, ink, layout};

use super::{card, section_title};
use crate::nav::Page;
use crate::shell::{ContextMenu, Shell};
use crate::state::{AppState, Row};

const CARD_W: f32 = 132.0;
/// Continue watching keeps this many shows (NP-11).
const SHELF_LIMIT: usize = 20;
const DONE_LIMIT: usize = 8;

/// One Continue watching show, read from the store before any element is built.
struct Watch {
    id: AnimeId,
    title: SharedString,
    progress: u32,
    total: Option<u32>,
    /// The episode Play would start.
    next: u32,
    /// The next episode's file is in the library (LIBR-05).
    next_on_disk: bool,
    /// A change to this entry waits in the update queue.
    queued: bool,
    playing: bool,
}

impl Watch {
    fn finished(&self) -> bool {
        self.total.is_some_and(|t| self.progress >= t)
    }

    fn caption(&self) -> String {
        match self.total {
            _ if self.finished() => "Finished".to_string(),
            Some(t) => format!("Ep {} of {t}", self.next),
            None => format!("Ep {}", self.next),
        }
    }
}

impl Shell {
    pub(crate) fn load_home(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, _| s.posters.forget_missing());
    }

    /// Home draws its own greeting instead of the shared title row.
    pub(crate) fn home_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let body = self.home_body(&theme, cx);
        seiton_ui::scroll::scroll_column(
            "page-scroll",
            &self.scroll,
            div().px(px(40.0)).pt(px(36.0)).pb(px(44.0)).child(body),
        )
        .into_any_element()
    }

    pub(crate) fn anime_card(
        &mut self,
        theme: &Theme,
        key: &str,
        id: AnimeId,
        title: SharedString,
        caption: SharedString,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let anime = self
            .state
            .read(cx)
            .row(id)
            .map(|r| r.anime.clone())
            .or_else(|| self.pages.search.anime(id));
        let source = anime.and_then(|a| self.poster_of(&a, cx));
        let playing = super::list_library::is_playing(self.state.read(cx), id);
        div()
            .id(ElementId::from(SharedString::from(format!(
                "{key}-{}",
                id.0
            ))))
            .cursor_pointer()
            .rounded(px(8.0))
            .child(card(
                theme,
                ElementId::from(SharedString::from(format!("{key}-poster-{}", id.0))),
                source,
                CARD_W,
                title,
                caption,
            ))
            .when(playing, |el| {
                el.relative()
                    .child(super::list_library::playing_badge(theme))
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                this.select(id, cx);
                if ev.click_count() >= 1 {
                    this.open_details(id, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.open_menu(
                        ContextMenu {
                            anime: id,
                            position: ev.position,
                        },
                        cx,
                    )
                }),
            )
            .into_any_element()
    }

    fn card_strip(
        &mut self,
        theme: &Theme,
        key: &str,
        items: Vec<(AnimeId, SharedString, SharedString)>,
        cx: &mut Context<Self>,
    ) -> Div {
        div().flex().flex_row().flex_wrap().gap(px(16.0)).children(
            items
                .into_iter()
                .map(|(id, t, c)| self.anime_card(theme, key, id, t, c, cx)),
        )
    }

    fn home_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let state = self.state.read(cx);
        if state.rows.is_empty() {
            // SHELL-03: first run offers the account setup.
            let no_account = state.viewer.is_none() && state.settings.account.username.is_empty();
            return self.home_welcome(theme, no_account, cx);
        }
        let has_account = state.viewer.is_some() || !state.settings.account.username.is_empty();
        let now = AppState::now();
        let week_ago = now - 7 * 86_400;
        let history = state.services.store.history_list(500).unwrap_or_default();
        let watched_week = history
            .iter()
            .filter(|h| h.time >= week_ago && h.episode.is_some())
            .count();
        let queue = state.services.store.queue_list().unwrap_or_default();
        let queued: HashSet<AnimeId> = queue.iter().map(|q| q.anime_id).collect();

        let mut rows: Vec<Arc<Row>> = state.rows_in(ListGroup::Watching).cloned().collect();
        rows.sort_by_key(|r| Reverse(r.entry.updated_at));
        let watching: Vec<Watch> = rows
            .iter()
            .take(SHELF_LIMIT)
            .map(|r| {
                let id = r.anime.id;
                let total = r.anime.total_episodes();
                let next = seiton_library::next_episode_number(Some(&r.entry), total);
                let finished = total.is_some_and(|t| r.entry.progress >= t);
                Watch {
                    id,
                    title: r.title.clone(),
                    progress: r.entry.progress,
                    total,
                    next,
                    next_on_disk: !finished && state.available_episodes(id).contains(&next),
                    queued: queued.contains(&id),
                    playing: super::list_library::is_playing(state, id),
                }
            })
            .collect();
        // "Last watched": the newest episode change in the history, else the entry's edit time.
        let last_watched = watching.first().map(|w| {
            history
                .iter()
                .find(|h| h.anime_id == w.id && h.episode.is_some())
                .map(|h| h.time)
                .or_else(|| rows.first().map(|r| r.entry.updated_at))
                .unwrap_or(0)
        });

        let mut finished: Vec<Arc<Row>> = state
            .rows_in(ListGroup::Completed)
            .filter(|r| r.entry.updated_at >= week_ago || r.entry.status == ListStatus::Completed)
            .cloned()
            .collect();
        finished.sort_by_key(|r| Reverse(r.entry.updated_at));
        let finished: Vec<_> = finished
            .iter()
            .take(DONE_LIMIT)
            .map(|r| {
                let caption = state.score_format().format_or(r.entry.score, "Unscored");
                (r.anime.id, r.title.clone(), caption.into())
            })
            .collect();
        let watching_count = state.list_counts[0];

        let header = home_header(
            theme,
            format!(
                "{watching_count} watching · {watched_week} episode updates in the last 7 days"
            ),
            has_account.then_some(queue.len()),
        );

        let mut body = div().flex().flex_col().gap(px(44.0)).child(header);
        let _ = last_watched;
        let watching: Vec<_> = watching
            .iter()
            .map(|w| (w.id, w.title.clone(), w.caption().into()))
            .collect();
        body = body.child(section_title(theme, "Continue watching"));
        body = if watching.is_empty() {
            body.child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child("Nothing in Watching. Start something from Planning or Search."),
            )
        } else {
            body.child(self.card_strip(theme, "cw", watching, cx))
        };
        body.when(!finished.is_empty(), |b| {
            b.child(section_title(theme, "Recently completed"))
                .child(self.card_strip(theme, "done", finished, cx))
        })
    }

    /// Empty list and first run (SHELL-03): what Home will hold, and how to get there.
    fn home_welcome(&mut self, theme: &Theme, no_account: bool, cx: &mut Context<Self>) -> Div {
        let (title, hint) = if no_account {
            (
                "Welcome to Seiton",
                "Set up your AniList account now? You can also add anime from Search and sync later.",
            )
        } else {
            (
                "Your list is empty",
                "Add anime from Search; they are saved locally and synced to AniList.",
            )
        };
        let go = |page: Page| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.state.update(cx, |s, cx| s.navigate(page, cx));
            })
        };
        let mut actions = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(6.0))
            .mt(px(16.0));
        actions = if no_account {
            actions
                .child(
                    action_button(theme, Icon::User, "Set up account", true)
                        .id("first-run-setup")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_settings_at(super::settings::SettingsPage::Account, cx)
                        })),
                )
                .child(
                    action_button(theme, Icon::Search, "Search anime", false)
                        .id("first-run-search")
                        .on_click(go(Page::Search)),
                )
        } else {
            actions
                .child(
                    action_button(theme, Icon::Search, "Search anime", true)
                        .id("empty-search")
                        .on_click(go(Page::Search)),
                )
                .child(
                    action_button(theme, Icon::Calendar, "Browse this season", false)
                        .id("empty-seasons")
                        .on_click(go(Page::Seasons)),
                )
        };
        let text = div()
            .flex_1()
            .min_w(px(280.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .max_w(px(420.0))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child(hint),
            )
            .child(actions);
        let side = if no_account {
            setup_steps(theme)
        } else {
            empty_shelf(theme)
        };
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(28.0))
            .py(px(40.0))
            .child(text)
            .child(side)
    }
}

/// "Welcome back", the week in one line, and the sync state when there is an account.
fn home_header(theme: &Theme, summary: String, queued: Option<usize>) -> Div {
    let greeting = div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .min_w_0()
        .child(
            div()
                .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("Welcome back"),
        )
        .child(
            div()
                .text_size(ui_size(layout::TEXT_BODY))
                .text_color(theme.text_faint)
                .child(summary),
        );
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(greeting)
        .when_some(queued, |el, n| el.child(sync_chip(theme, n)))
}

/// Offline is normal: unsent changes are "waiting", in grey, never a warning.
fn sync_chip(theme: &Theme, queued: usize) -> Div {
    let (color, glyph, text) = match queued {
        0 => (
            theme.text_faint,
            Icon::Check,
            "Synced with AniList".to_string(),
        ),
        1 => (
            theme.text_muted,
            Icon::Cloud,
            "Waiting to sync · 1 change".to_string(),
        ),
        n => (
            theme.text_muted,
            Icon::Cloud,
            format!("Waiting to sync · {n} changes"),
        ),
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .pl(px(8.0))
        .pr(px(10.0))
        .py(px(4.0))
        .rounded_full()
        .border_1()
        .border_color(theme.border)
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(color)
        .child(icon(glyph).size(px(13.0)).text_color(color))
        .child(text)
}

/// A button with a leading icon: the solid plate for the main action, else a hairline outline.
fn action_button(theme: &Theme, glyph: Icon, label: &'static str, primary: bool) -> Div {
    let fg = if primary { theme.on_solid } else { theme.text };
    let base = div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .px(px(12.0))
        .py(px(7.0))
        .rounded(px(8.0))
        .text_size(ui_size(layout::TEXT_BODY))
        .text_color(fg)
        .cursor_pointer();
    let base = if primary {
        base.bg(theme.solid)
            .font_weight(gpui::FontWeight::MEDIUM)
            .hover(|s| s.opacity(0.9))
    } else {
        base.border_1()
            .border_color(theme.border_strong)
            .hover(|s| s.bg(ink(0.06)))
    };
    base.child(icon(glyph).size(px(13.0)).text_color(fg))
        .child(label)
}

/// First run: the three steps that fill Home.
fn setup_steps(theme: &Theme) -> Div {
    let step = |n: usize, title: &'static str, hint: &'static str| {
        let on = n == 1;
        div()
            .flex()
            .flex_row()
            .items_start()
            .gap(px(12.0))
            .p(px(12.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .child(
                div()
                    .flex_none()
                    .size(px(26.0))
                    .rounded(px(7.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .bg(if on { theme.accent_strong } else { ink(0.06) })
                    .text_color(if on {
                        theme.on_accent
                    } else {
                        theme.text_muted
                    })
                    .child(n.to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_BODY))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .child(hint),
                    ),
            )
    };
    div()
        .flex_1()
        .min_w(px(280.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(step(
            1,
            "Connect AniList",
            "Imports your list. Optional; Seiton works without an account.",
        ))
        .child(step(
            2,
            "Add a library folder",
            "Settings > Library. Lets Home play the next episode in one click.",
        ))
        .child(step(
            3,
            "Add something to watch",
            "Continue watching fills in from your list.",
        ))
}

/// Empty list: the outline of the shelf that will fill in.
fn empty_shelf(theme: &Theme) -> Div {
    div()
        .flex_1()
        .min_w(px(280.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(section_title(theme, "Continue watching"))
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(14.0))
                .opacity(0.5)
                .children((0..4).map(|_| {
                    div()
                        .w(px(96.0))
                        .h(px(144.0))
                        .rounded(px(8.0))
                        .border_1()
                        .border_dashed()
                        .border_color(theme.border_strong)
                })),
        )
}
