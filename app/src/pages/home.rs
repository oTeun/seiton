//! Home dashboard (NAV-10, NP-11): a greeting with the sync state, an "Up next" hero for the
//! Watching entry changed last, Continue watching as one scrolling shelf, and recently completed.
//! Renders offline from the store. Airing times live on the Schedule page.

use seiton_ui::typography::ui_size;
use std::cmp::Reverse;
use std::collections::HashSet;
use std::sync::Arc;

use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, InteractiveElement as _, IntoElement as _,
    MouseButton, MouseDownEvent, ObjectFit, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, div, img, linear_color_stop,
    linear_gradient, prelude::FluentBuilder as _, px, relative,
};
use seiton_core::format::format_relative_time;
use seiton_core::{Anime, AnimeId, ListGroup, ListStatus};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, ink, layout};

use super::{card, section_title};
use crate::nav::Page;
use crate::shell::{ContextMenu, Shell};
use crate::state::{AppState, Row};

/// Search result cards (`anime_card`, shared with the Search page).
const CARD_W: f32 = 132.0;
/// Continue watching keeps this many shows (NP-11).
const SHELF_LIMIT: usize = 20;
const SHELF_W: f32 = 140.0;
const HERO_H: f32 = 268.0;
const HERO_POSTER_W: f32 = 120.0;
const DONE_LIMIT: usize = 8;
const DONE_ROW_W: f32 = 300.0;
const DONE_THUMB_W: f32 = 34.0;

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

/// One recently completed show.
struct Done {
    id: AnimeId,
    title: SharedString,
    /// "Finished 2 Oct 2026", or "Completed" when the date is unknown.
    when: SharedString,
    score: SharedString,
    scored: bool,
}

impl Watch {
    fn finished(&self) -> bool {
        self.total.is_some_and(|t| self.progress >= t)
    }

    /// Share watched, for the progress bars; none when the total is unknown.
    fn ratio(&self) -> Option<f32> {
        self.total
            .filter(|t| *t > 0)
            .map(|t| (self.progress as f32 / t as f32).min(1.0))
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
        let finished: Vec<Done> = finished
            .iter()
            .take(DONE_LIMIT)
            .map(|r| {
                let date = r.entry.completed_at.display("");
                Done {
                    id: r.anime.id,
                    title: r.title.clone(),
                    when: if date.is_empty() {
                        "Completed".into()
                    } else {
                        format!("Finished {date}").into()
                    },
                    score: state
                        .score_format()
                        .format_or(r.entry.score, "Unscored")
                        .into(),
                    scored: r.entry.score > 0,
                }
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
        if let (Some(first), Some(last)) = (watching.first(), last_watched) {
            body = body.child(self.up_next_hero(theme, first, last, now, cx));
        }
        body = body.child(self.continue_watching(theme, &watching, watching_count, cx));
        if !finished.is_empty() {
            body = body.child(self.recently_completed(theme, &finished, cx));
        }
        body
    }

    /// The show changed last, on its banner, one click from playing (NP-11).
    fn up_next_hero(
        &mut self,
        theme: &Theme,
        w: &Watch,
        last_watched: i64,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = w.id;
        let anime = self.state.read(cx).row(id).map(|r| r.anime.clone());
        let banner = anime.as_ref().and_then(|a| self.home_banner(a, cx));
        let has_banner = anime.as_ref().is_some_and(|a| a.banner_url.is_some());
        let cover = anime.as_ref().and_then(|a| self.poster_of(a, cx));
        let white = gpui::white();

        // The banner always sits under a dark wash, so the white text reads in both themes.
        let art = div()
            .absolute()
            .size_full()
            .bg(gpui::hsla(0.0, 0.0, 0.12, 1.0))
            .when_some(banner, |el, source| {
                el.child(
                    img(source)
                        .absolute()
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .opacity(if has_banner { 1.0 } else { 0.6 }),
                )
            })
            .child(div().absolute().size_full().bg(linear_gradient(
                90.0,
                linear_color_stop(gpui::black().opacity(0.78), 0.0),
                linear_color_stop(gpui::black().opacity(0.05), 1.0),
            )));

        let eyebrow = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(10.0))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(white.opacity(0.78));
        let eyebrow = if w.playing {
            eyebrow
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .pl(px(6.0))
                        .pr(px(9.0))
                        .py(px(2.0))
                        .rounded_full()
                        .bg(theme.accent_strong)
                        .text_color(theme.on_accent)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(icon(Icon::Play).size(px(11.0)).text_color(theme.on_accent))
                        .child("Playing now in mpv"),
                )
                .child(format!("Episode {}", w.next))
        } else {
            eyebrow.child(format!(
                "Up next · Last watched {}",
                format_relative_time(last_watched, now, "a while ago")
            ))
        };

        let progress = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .max_w(px(460.0))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(white.opacity(0.85))
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(match w.total {
                        Some(t) => format!("{} / {t}", w.progress),
                        None => format!("{} watched", w.progress),
                    }),
            )
            .when_some(w.ratio(), |el, ratio| {
                el.child(
                    div()
                        .flex_1()
                        .h(px(5.0))
                        .rounded_full()
                        .bg(white.opacity(0.2))
                        .child(div().h_full().w(relative(ratio)).rounded_full().bg(white)),
                )
            });

        let mut actions = div().flex().flex_row().flex_wrap().gap(px(6.0));
        actions = if w.playing {
            actions.child(
                hero_button("Open Now Playing", None, true)
                    .id("home-now-playing")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |s, cx| s.navigate(Page::NowPlaying, cx));
                    })),
            )
        } else if w.next_on_disk {
            actions.child(
                hero_button(format!("Play episode {}", w.next), Some(Icon::Play), true)
                    .id("home-play-next")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |s, cx| s.play_next(id, cx));
                    })),
            )
        } else if !w.finished() {
            // TOR-*: the next episode is not on disk yet.
            actions.child(
                hero_button("Find torrents", Some(Icon::Cloud), true)
                    .id("home-find-torrents")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_find_torrents(id, window, cx);
                    })),
            )
        } else {
            actions
        };
        actions = actions.child(
            hero_button("Open anime page", None, false)
                .id("home-open-anime")
                .on_click(cx.listener(move |this, _, _, cx| this.open_details(id, cx))),
        );

        let text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(eyebrow)
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(white)
                    .child(w.title.clone()),
            )
            .child(progress)
            .child(actions);

        div()
            .id("home-up-next")
            .relative()
            .w_full()
            .min_h(px(HERO_H))
            .flex()
            .flex_row()
            .items_end()
            .rounded(px(12.0))
            .overflow_hidden()
            .border_1()
            .border_color(theme.border)
            .child(art)
            .child(
                div()
                    .relative()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_end()
                    .gap(px(28.0))
                    .p(px(32.0))
                    .child(poster(theme, "home-up-next-poster", cover, HERO_POSTER_W))
                    .child(text),
            )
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

    /// Banner for the hero: AniList's banner, else the blurred cover; requested after this
    /// frame. Same rule as the anime page.
    fn home_banner(&self, anime: &Anime, cx: &mut Context<Self>) -> Option<gpui::ImageSource> {
        let (url, blur) = match (&anime.banner_url, &anime.cover_url) {
            (Some(b), _) => (b.clone(), false),
            (None, Some(c)) => (c.clone(), true),
            (None, None) => return None,
        };
        if let Some(source) = self.state.read(cx).banner.get(&url, blur) {
            return Some(source);
        }
        let state = self.state.clone();
        cx.defer(move |cx| state.update(cx, |s, cx| s.request_banner(&url, blur, cx)));
        None
    }

    /// Continue watching: one row that scrolls sideways, newest first.
    fn continue_watching(
        &mut self,
        theme: &Theme,
        watching: &[Watch],
        count: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let link = (count > 0).then(|| {
            text_link(
                theme,
                "home-all-watching",
                format!("All {count} in Watching"),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |s, cx| {
                    s.navigate(Page::AnimeList(ListGroup::Watching), cx)
                });
            }))
        });
        let section = div().flex().flex_col().gap(px(16.0)).child(section_head(
            theme,
            "Continue watching",
            link,
        ));
        if watching.is_empty() {
            return section.child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child("Nothing in Watching. Start something from Planning or Search."),
            );
        }
        let cards: Vec<AnyElement> = watching
            .iter()
            .map(|w| self.shelf_card(theme, w, cx))
            .collect();
        let mut shelf = div()
            .id("home-shelf")
            .w_full()
            .flex()
            .flex_row()
            .gap(px(22.0))
            .pb(px(10.0))
            .overflow_x_scroll()
            .children(cards);
        // The mouse wheel keeps scrolling the page; sideways scrolling moves the shelf.
        shelf.style().restrict_scroll_to_axis = Some(true);
        section.child(shelf)
    }

    /// A shelf poster with progress along its bottom edge and a "New" badge when the next
    /// episode is on disk. Click opens the anime page; right-click opens the list menu.
    fn shelf_card(&mut self, theme: &Theme, w: &Watch, cx: &mut Context<Self>) -> AnyElement {
        let id = w.id;
        let anime = self.state.read(cx).row(id).map(|r| r.anime.clone());
        let source = anime.and_then(|a| self.poster_of(&a, cx));
        let cover = div()
            .relative()
            .rounded(px(SHELF_W * 0.06))
            .overflow_hidden()
            .child(poster(
                theme,
                ElementId::from(SharedString::from(format!("cw-poster-{}", id.0))),
                source,
                SHELF_W,
            ))
            .when(w.next_on_disk, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(6.0))
                        .right(px(6.0))
                        .px(px(7.0))
                        .rounded_full()
                        .bg(theme.accent_strong)
                        .text_color(theme.on_accent)
                        .text_size(ui_size(layout::TEXT_TINY))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child("New"),
                )
            })
            .when(w.playing, |el| {
                el.child(super::list_library::playing_badge(theme))
            })
            .when_some(w.ratio(), |el, ratio| {
                el.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(4.0))
                        .bg(gpui::black().opacity(0.45))
                        .child(div().h_full().w(relative(ratio)).bg(theme.accent)),
                )
            });
        let caption = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_faint)
            .child(w.caption())
            // Offline is normal: an unsent change is a grey cloud, never a warning.
            .when(w.queued, |el| {
                el.child(
                    icon(Icon::Cloud)
                        .size(px(12.0))
                        .text_color(theme.text_muted),
                )
            });
        div()
            .id(ElementId::from(SharedString::from(format!("cw-{}", id.0))))
            .w(px(SHELF_W))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .cursor_pointer()
            .child(cover)
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .line_height(ui_size(17.0))
                    // Two lines, always: captions line up along the shelf.
                    .h(ui_size(34.0))
                    .overflow_hidden()
                    .child(w.title.clone()),
            )
            .child(caption)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.select(id, cx);
                this.open_details(id, cx);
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

    /// Recently completed: compact rows in columns, with the score as plain text.
    fn recently_completed(&mut self, theme: &Theme, done: &[Done], cx: &mut Context<Self>) -> Div {
        let link = text_link(theme, "home-all-completed", "Completed list".to_string()).on_click(
            cx.listener(|this, _, _, cx| {
                this.state.update(cx, |s, cx| {
                    s.navigate(Page::AnimeList(ListGroup::Completed), cx)
                });
            }),
        );
        let rows: Vec<AnyElement> = done.iter().map(|d| self.done_row(theme, d, cx)).collect();
        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(section_head(theme, "Recently completed", Some(link)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_x(px(40.0))
                    .gap_y(px(6.0))
                    .children(rows),
            )
    }

    fn done_row(&mut self, theme: &Theme, d: &Done, cx: &mut Context<Self>) -> AnyElement {
        let id = d.id;
        let anime = self.state.read(cx).row(id).map(|r| r.anime.clone());
        let source = anime.and_then(|a| self.poster_of(&a, cx));
        div()
            .id(ElementId::from(SharedString::from(format!(
                "done-{}",
                id.0
            ))))
            .w(px(DONE_ROW_W))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(14.0))
            .px(px(6.0))
            .py(px(8.0))
            .rounded(px(8.0))
            .cursor_pointer()
            .hover(|s| s.bg(ink(0.06)))
            .child(poster(
                theme,
                ElementId::from(SharedString::from(format!("done-poster-{}", id.0))),
                source,
                DONE_THUMB_W,
            ))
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
                            .truncate()
                            .child(d.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .child(d.when.clone()),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(if d.scored {
                        theme.text_muted
                    } else {
                        theme.text_faint
                    })
                    .child(d.score.clone()),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.select(id, cx);
                this.open_details(id, cx);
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

/// Section label with an optional link on the right.
fn section_head(theme: &Theme, title: &str, link: Option<gpui::Stateful<Div>>) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(section_title(theme, title))
        .when_some(link, |el, link| el.child(link))
}

/// Accent text link, as on the anime page.
fn text_link(theme: &Theme, id: &'static str, label: String) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.accent)
        .cursor_pointer()
        .hover(|s| s.opacity(0.8))
        .child(label)
}

/// Buttons on the hero's dark wash: a white plate for the main action, else white text.
fn hero_button(label: impl Into<SharedString>, glyph: Option<Icon>, primary: bool) -> Div {
    let white = gpui::white();
    let fg = if primary {
        gpui::hsla(0.0, 0.0, 0.07, 1.0)
    } else {
        white.opacity(0.85)
    };
    let base = div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .px(px(14.0))
        .py(px(8.0))
        .rounded(px(8.0))
        .text_size(ui_size(layout::TEXT_BODY))
        .text_color(fg)
        .cursor_pointer();
    let base = if primary {
        base.bg(white)
            .font_weight(gpui::FontWeight::MEDIUM)
            .hover(|s| s.opacity(0.9))
    } else {
        base.hover(move |s| s.bg(white.opacity(0.12)).text_color(white))
    };
    base.when_some(glyph, |el, glyph| {
        el.child(icon(glyph).size(px(12.0)).text_color(fg))
    })
    .child(label.into())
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
