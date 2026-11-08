//! Home dashboard (NAV-10, NP-11): a greeting with the sync state, an "Up next" hero for the
//! Watching entry changed last, Continue watching as one scrolling shelf, then compact rows for
//! what airs soon (from the cached schedule), recently started and recently completed.
//! A new install sees the first-run steps here instead (SHELL-03, #155). Renders offline from
//! the store.

use seiton_ui::typography::ui_size;
use std::cmp::Reverse;
use std::sync::Arc;

use gpui::{
    AnyElement, ClickEvent, Context, Div, InteractiveElement as _, IntoElement as _, MouseButton,
    MouseDownEvent, ObjectFit, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, div, img, linear_color_stop, linear_gradient,
    prelude::FluentBuilder as _, px, relative,
};
use seiton_core::format::format_relative_time;
use seiton_core::{Anime, AnimeId, FuzzyDate, ListGroup, ListStatus};
use seiton_store::AiringRow;
use seiton_sync::AuthState;
use seiton_ui::button::icon_button;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::poster::poster;
use seiton_ui::scroll::Sideways;
use seiton_ui::theme::{Theme, ink, layout, wash};

use super::anime_item::ItemScope;
use super::cards::{CardSpec, Foot};
use super::section_title;
use crate::nav::Page;
use crate::shell::{ContextMenu, Shell};
use crate::state::{AppState, Row};
use seiton_ui::anime::{RowSlots, anime_row};

/// Continue watching keeps this many shows (NP-11).
const SHELF_LIMIT: usize = 20;
const SHELF_W: f32 = 140.0;
const HERO_H: f32 = 300.0;
const HERO_POSTER_W: f32 = 148.0;
const DONE_LIMIT: usize = 8;
const DONE_ROW_W: f32 = 300.0;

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
    playing: bool,
}

/// How many lines Now Playing's idle queue shows.
const IDLE_QUEUE_LEN: usize = 6;

/// Airing soon and Recently started keep this many rows (NP-11).
const LINES_LIMIT: usize = 8;
/// Airing soon looks this far ahead.
const AIRING_AHEAD_SECS: i64 = 7 * 86_400;
/// Recently started looks this far back.
const STARTED_WITHIN_DAYS: i64 = 30;

/// One compact row of Airing soon, Recently started or Recently completed.
struct Line {
    id: AnimeId,
    /// Under the title: "Finished 2 Oct 2026", "Episode 5 · in 3h 20m", "Started 1 Nov 2026".
    sub: SharedString,
    /// After the title: the score, or nothing.
    trailing: SharedString,
    /// The trailing text reads as a value (a score) rather than a placeholder.
    bright: bool,
}

/// Airing soon (NP-11, AIR-*): the next episode of each `listed` anime airing within the
/// next week, soonest first. `airing` is the cached schedule, in any order.
fn airing_soon(
    airing: &[AiringRow],
    listed: impl Fn(AnimeId) -> bool,
    now: i64,
) -> Vec<&AiringRow> {
    let mut next: Vec<&AiringRow> = Vec::new();
    let mut soon: Vec<&AiringRow> = airing
        .iter()
        .filter(|a| a.airing_at >= now && a.airing_at < now + AIRING_AHEAD_SECS)
        .filter(|a| listed(a.anime_id))
        .collect();
    soon.sort_by_key(|a| a.airing_at);
    for a in soon {
        if !next.iter().any(|n| n.anime_id == a.anime_id) {
            next.push(a);
        }
        if next.len() == LINES_LIMIT {
            break;
        }
    }
    next
}

/// Recently started (NP-11): entries whose start date is within the last month, newest
/// first. Planning entries have not started.
fn recently_started(rows: &[Arc<Row>], today: &FuzzyDate) -> Vec<Arc<Row>> {
    let mut started: Vec<(i64, Arc<Row>)> = rows
        .iter()
        .filter(|r| r.entry.status.group() != ListGroup::Planning)
        .filter_map(|r| {
            let ago = today.days_since(&r.entry.started_at)?;
            (0..=STARTED_WITHIN_DAYS)
                .contains(&ago)
                .then(|| (ago, r.clone()))
        })
        .collect();
    started.sort_by_key(|(ago, r)| (*ago, Reverse(r.entry.updated_at)));
    started
        .into_iter()
        .take(LINES_LIMIT)
        .map(|(_, r)| r)
        .collect()
}

/// The shelf's glide key.
const SHELF_GLIDE: &str = "home-shelf";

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

    /// What comes next; the cover already shows watched / total (UX.md D4).
    fn caption(&self) -> String {
        match () {
            _ if self.finished() => "Finished".to_string(),
            _ if self.next_on_disk => format!("Next: ep {} \u{b7} on disk", self.next),
            _ => format!("Next: ep {}", self.next),
        }
    }
}

impl Shell {
    pub(crate) fn load_home(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, _| {
            s.posters.forget_missing();
            // Airing soon reads the cached schedule (NP-11).
            s.reload_airing();
        });
        // Fetches only when the cached schedule is stale and Seiton is online.
        self.refresh_schedule(false, cx);
    }

    /// Home draws its own greeting instead of the shared title row.
    pub(crate) fn home_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let body = self.home_body(&theme, cx);
        seiton_ui::scroll::scroll_column(
            "page-scroll",
            &self.scroll,
            div()
                .px(px(layout::PAGE_GUTTER))
                .pt(px(layout::PAGE_TOP + 8.0))
                .pb(px(44.0))
                .child(body),
        )
        .into_any_element()
    }

    fn home_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let state = self.state.read(cx);
        if !state.settings.onboarded {
            return self.onboarding(theme, cx);
        }
        let has_account = state.viewer.is_some() || !state.settings.account.username.is_empty();
        if state.rows.is_empty() {
            return self.home_empty(theme, has_account, cx);
        }
        let now = AppState::now();
        let week_ago = now - 7 * 86_400;
        let history = state.history.clone();
        let watched_week = history
            .iter()
            .filter(|h| h.time >= week_ago && h.episode.is_some())
            .count();
        let queued = state.queue.len();

        let (rows, watching) = watch_rows(state);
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
        let score_line = |r: &Row, sub: String| Line {
            id: r.anime.id,
            sub: sub.into(),
            trailing: state
                .score_format()
                .format_or(r.entry.score, "Unscored")
                .into(),
            bright: r.entry.score > 0,
        };
        let finished: Vec<Line> = finished
            .iter()
            .take(DONE_LIMIT)
            .map(|r| {
                let date = r.entry.completed_at.display("");
                let sub = if date.is_empty() {
                    "Completed".to_string()
                } else {
                    format!("Finished {date}")
                };
                score_line(r, sub)
            })
            .collect();
        // NP-11: what airs in the next week, from the cached schedule (AIR-*).
        let airing: Vec<Line> = airing_soon(
            &state.airing,
            |id| {
                state.row(id).is_some_and(|r| {
                    matches!(
                        r.entry.status.group(),
                        ListGroup::Watching | ListGroup::Planning
                    )
                })
            },
            now,
        )
        .into_iter()
        .map(|a| Line {
            id: a.anime_id,
            sub: format!(
                "Episode {} \u{b7} {}",
                a.episode,
                super::schedule::relative_airing(a.airing_at, now)
            )
            .into(),
            trailing: SharedString::default(),
            bright: false,
        })
        .collect();
        let started: Vec<Line> = recently_started(&state.rows, &AppState::today())
            .iter()
            .map(|r| score_line(r, format!("Started {}", r.entry.started_at.display(""))))
            .collect();
        let watching_count = state.list_counts[0];

        let header = home_header(
            theme,
            // A zero week says nothing; leave it out.
            match watched_week {
                0 => format!("{watching_count} watching"),
                n => format!("{watching_count} watching · {n} episode updates in the last 7 days"),
            },
            has_account.then_some(queued),
        );

        let mut body = div().flex().flex_col().gap(px(44.0)).child(header);
        if let (Some(first), Some(last)) = (watching.first(), last_watched) {
            body = body.child(self.up_next_hero(theme, first, last, now, cx));
        }
        // The hero is the first one: the shelf holds what comes after it.
        if watching.len() > 1 {
            body = body.child(self.continue_watching(theme, &watching[1..], watching_count, cx));
        }
        if !airing.is_empty() {
            let link = text_link(theme, "home-schedule", "Schedule".to_string()).on_click(
                cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |s, cx| s.navigate(Page::Schedule, cx));
                }),
            );
            body = body.child(self.line_section(theme, "Airing soon", link, &airing, cx));
        }
        if !started.is_empty() {
            let link = text_link(theme, "home-watching", "Watching list".to_string()).on_click(
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, cx| {
                        s.navigate(Page::AnimeList(ListGroup::Watching.into()), cx)
                    });
                }),
            );
            body = body.child(self.line_section(theme, "Recently started", link, &started, cx));
        }
        if !finished.is_empty() {
            let link = text_link(theme, "home-all-completed", "Completed list".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, cx| {
                        s.navigate(Page::AnimeList(ListGroup::Completed.into()), cx)
                    });
                }));
            body = body.child(self.line_section(theme, "Recently completed", link, &finished, cx));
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
                        // overflow_hidden clips square: every layer carries the corner.
                        .rounded(px(layout::CARD_RADIUS - 1.0))
                        .object_fit(ObjectFit::Cover)
                        .opacity(if has_banner { 1.0 } else { 0.6 }),
                )
            })
            .child(
                div()
                    .absolute()
                    .size_full()
                    .rounded(px(layout::CARD_RADIUS - 1.0))
                    .bg(linear_gradient(
                        90.0,
                        linear_color_stop(gpui::black().opacity(0.78), 0.0),
                        linear_color_stop(gpui::black().opacity(0.05), 1.0),
                    )),
            );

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
                        .child(
                            div()
                                .h_full()
                                .w(relative(ratio))
                                .rounded_full()
                                .bg(theme.accent_strong),
                        ),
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
                hero_button("Find torrents", Some(Icon::Magnet), true)
                    .id("home-find-torrents")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_find_torrents(id, None, window, cx);
                    })),
            )
        } else {
            actions
        };
        actions = actions.child(
            hero_button("Details", Some(Icon::Info), false)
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
                    .text_size(ui_size(layout::TEXT_DISPLAY))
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
            .rounded(px(layout::CARD_RADIUS))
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
                    // The poster opens the anime page like every other cover (#104).
                    .child(
                        div()
                            .id("home-up-next-cover")
                            .flex_none()
                            .cursor_pointer()
                            .child(poster(theme, "home-up-next-poster", cover, HERO_POSTER_W))
                            .on_click(cx.listener(move |this, _, _, cx| this.open_details(id, cx))),
                    )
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

    /// Now Playing's idle queue: what's next after the first, as a list to pick from. Home has
    /// the poster shelf; this page is about what to start, so episode and file come first.
    pub(super) fn idle_queue(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let (_, watching) = watch_rows(self.state.read(cx));
        let rest: Vec<&Watch> = watching
            .iter()
            .skip(1)
            .filter(|w| !w.finished())
            .take(IDLE_QUEUE_LEN)
            .collect();
        if rest.is_empty() {
            return None;
        }
        let rows: Vec<AnyElement> = rest
            .into_iter()
            .enumerate()
            .map(|(i, w)| self.queue_row(theme, w, i == 0, cx))
            .collect();
        let count = self.state.read(cx).list_counts[0];
        let link = text_link(theme, "np-all-watching", format!("All {count} in Watching"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |s, cx| {
                    s.navigate(Page::AnimeList(ListGroup::Watching.into()), cx)
                });
            }));
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(layout::SPACE_MD))
                .child(section_head(theme, "Up next", Some(link)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .rounded(px(layout::CARD_RADIUS))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.surface_card)
                        .overflow_hidden()
                        .children(rows),
                ),
        )
    }

    /// One queue line: poster, title, next episode and progress; Play when the file is here.
    fn queue_row(
        &mut self,
        theme: &Theme,
        w: &Watch,
        first: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = w.id;
        let cover = self
            .state
            .read(cx)
            .row(id)
            .map(|r| r.anime.clone())
            .and_then(|a| crate::posters::poster_for(&self.state, &a, cx));
        let ratio = w
            .total
            .filter(|t| *t > 0)
            .map(|t| (w.progress as f32 / t as f32).clamp(0.0, 1.0));
        let progress = match w.total {
            Some(t) => format!("{} / {t}", w.progress),
            None => w.progress.to_string(),
        };
        div()
            .id(("np-queue-row", id.0 as usize))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_MD))
            .px(px(layout::SPACE_LG))
            .py(px(layout::SPACE_SM))
            .when(!first, |el| el.border_t_1().border_color(theme.border))
            .cursor_pointer()
            .hover(|s| s.bg(wash(0.04)))
            .on_click(cx.listener(move |this, _, _, cx| this.open_details(id, cx)))
            .child(poster(
                theme,
                ("np-queue-poster", id.0 as usize),
                cover,
                32.0,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .truncate()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(w.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_muted)
                            .child(w.caption()),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(120.0))
                    .h(px(4.0))
                    .rounded_full()
                    .bg(ink(0.10))
                    .children(ratio.map(|r| {
                        div()
                            .h_full()
                            .w(gpui::relative(r))
                            .rounded_full()
                            .bg(theme.accent_strong)
                    })),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(64.0))
                    .flex()
                    .justify_end()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(progress),
            )
            .child(div().flex_none().w(px(28.0)).when(w.next_on_disk, |el| {
                el.child(
                    icon_button(theme, Icon::Play, true)
                        .id(("np-queue-play", id.0 as usize))
                        .size(px(28.0))
                        .tooltip(text_tooltip(format!("Play episode {}", w.next)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.state.update(cx, |s, cx| s.play_next(id, cx));
                        })),
                )
            }))
            .into_any_element()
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
                    s.navigate(Page::AnimeList(ListGroup::Watching.into()), cx)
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
        let entrance = self.first_load("home");
        let cards: Vec<AnyElement> = watching
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let card = self.shelf_card(theme, w, cx);
                if entrance {
                    let id = gpui::ElementId::NamedInteger("home-in".into(), w.id.0 as u64);
                    seiton_ui::motion::stagger_in(id, i, card)
                } else {
                    card
                }
            })
            .collect();
        let handle = self.pages.home_shelf.clone();
        let mut shelf = div()
            .id("home-shelf")
            .w_full()
            .flex()
            .flex_row()
            .gap(px(22.0))
            .pb(px(10.0))
            .overflow_x_scroll()
            .track_scroll(&handle)
            .children(cards);
        // The mouse wheel keeps scrolling the page; sideways scrolling moves the shelf.
        shelf.style().restrict_scroll_to_axis = Some(true);
        // Arrows and an edge fade on the sides with more to see (UX.md 4.4, Home).
        let x = -f32::from(handle.offset().x);
        let max = f32::from(handle.max_offset().x).max(0.0);
        let (more_left, more_right) = (x > 1.0, x < max - 1.0);
        let panel = theme.panel();
        let fade = |left: bool| {
            let el = div()
                .absolute()
                .top_0()
                .bottom(px(10.0))
                .w(px(56.0))
                .bg(linear_gradient(
                    if left { 90.0 } else { 270.0 },
                    linear_color_stop(panel, 0.0),
                    linear_color_stop(panel.opacity(0.0), 1.0),
                ));
            if left { el.left_0() } else { el.right_0() }
        };
        let arrow = |left: bool, cx: &mut Context<Self>| {
            let handle = handle.clone();
            div()
                .absolute()
                .top(px(SHELF_W * 0.75 - 16.0))
                .when(left, |el| el.left(px(-4.0)))
                .when(!left, |el| el.right(px(-4.0)))
                .rounded_full()
                .bg(theme.float_bg())
                .border_1()
                .border_color(theme.border_strong)
                .shadow_md()
                .child(
                    icon_button(
                        theme,
                        if left {
                            Icon::ChevronLeft
                        } else {
                            Icon::ChevronRight
                        },
                        true,
                    )
                    .id(if left { "shelf-left" } else { "shelf-right" })
                    .size(px(32.0))
                    .rounded_full()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let page = f32::from(handle.bounds().size.width) * 0.8;
                        let x = f32::from(handle.offset().x);
                        let to = if left { x + page } else { x - page };
                        seiton_ui::scroll::glide_to(SHELF_GLIDE, &Sideways(handle.clone()), to, cx);
                        cx.notify();
                    })),
                )
        };
        section.child(
            div()
                .relative()
                .child(shelf)
                .child(seiton_ui::scroll::glide_layer(
                    SHELF_GLIDE,
                    Sideways(handle.clone()),
                ))
                .when(more_left, |el| el.child(fade(true)).child(arrow(true, cx)))
                .when(more_right, |el| {
                    el.child(fade(false)).child(arrow(false, cx))
                }),
        )
    }

    /// A shelf card (#109): the shared poster card with progress along its foot and the
    /// "New" badge when the next episode is on disk. The shared click rules apply (#104).
    fn shelf_card(&mut self, theme: &Theme, w: &Watch, cx: &mut Context<Self>) -> AnyElement {
        let Some(anime) = self.state.read(cx).row(w.id).map(|r| r.anime.clone()) else {
            return div().into_any_element();
        };
        let spec = CardSpec {
            key: "home-shelf",
            width: SHELF_W,
            caption: w.caption().into(),
            foot: Foot::Progress,
            steps: false,
        };
        self.anime_card_item(theme, &anime, &spec, ItemScope::Plain, cx)
    }

    /// A section of compact rows in columns (Airing soon, Recently started, Recently
    /// completed), with `link` to the full page.
    fn line_section(
        &mut self,
        theme: &Theme,
        title: &str,
        link: gpui::Stateful<Div>,
        lines: &[Line],
        cx: &mut Context<Self>,
    ) -> Div {
        let rows: Vec<AnyElement> = lines
            .iter()
            .map(|d| self.line_row(theme, title, d, cx))
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(section_head(theme, title, Some(link)))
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

    /// A compact Home row (#109): the shared row with `d.sub` below the title and
    /// `d.trailing` after it. `section` keeps the element ids apart between sections.
    fn line_row(
        &mut self,
        theme: &Theme,
        section: &str,
        d: &Line,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = d.id;
        let Some(anime) = self.state.read(cx).row(id).map(|r| r.anime.clone()) else {
            return div().into_any_element();
        };
        let key = match section {
            "Airing soon" => "home-airing",
            "Recently started" => "home-started",
            _ => "home-done",
        };
        let m = self.row_model(&anime, key, ItemScope::Plain, (6.0, 6.0), cx);
        let slots = RowSlots {
            check: None,
            subline: Some(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child(d.sub.clone())
                    .into_any_element(),
            ),
            trailing: (!d.trailing.is_empty()).then(|| {
                div()
                    .flex_none()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(if d.bright {
                        theme.text_muted
                    } else {
                        theme.text_faint
                    })
                    .child(d.trailing.clone())
                    .into_any_element()
            }),
            cells: Vec::new(),
            preview: Some(self.preview_fn(id, cx)),
            title_tip: None,
        };
        let row = Self::item_events(anime_row(theme, &m, slots), id, ItemScope::Plain, cx);
        div()
            .w(px(DONE_ROW_W))
            .rounded(px(layout::CONTROL_RADIUS))
            .overflow_hidden()
            .child(row)
            .into_any_element()
    }

    /// Empty list: what Home will hold, and how to get there.
    fn home_empty(&mut self, theme: &Theme, has_account: bool, cx: &mut Context<Self>) -> Div {
        let hint = if has_account {
            "Add anime from Search; they are saved locally and synced to AniList."
        } else {
            "Add anime from Search; they are saved on this computer."
        };
        let go = |page: Page| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.state.update(cx, |s, cx| s.navigate(page, cx));
            })
        };
        let actions = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(6.0))
            .mt(px(16.0))
            .child(
                action_button(theme, Icon::Search, "Search anime", true)
                    .id("empty-search")
                    .on_click(go(Page::Search)),
            )
            .child(
                action_button(theme, Icon::Calendar, "Browse this season", false)
                    .id("empty-seasons")
                    .on_click(go(Page::Seasons)),
            );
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
                    .child("Your list is empty"),
            )
            .child(
                div()
                    .max_w(px(420.0))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child(hint),
            )
            .child(actions);
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(28.0))
            .py(px(40.0))
            .child(text)
            .child(empty_shelf(theme))
    }

    /// First run (SHELL-03, #155): connect AniList or go on without it, then add a library
    /// folder or leave it for later. Shows until both steps are settled, whatever the list holds.
    fn onboarding(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let state = self.state.read(cx);
        let logged_in = matches!(state.auth, AuthState::LoggedIn);
        let name = state.viewer.as_ref().map(|v| v.name.clone());
        let folders = state.settings.library.folders.clone();
        let (busy, error) = (
            self.pages.settings.login_busy,
            self.pages.settings.login_error.clone(),
        );
        let skipped = self.pages.onboarding_skipped_account;
        let account_done = logged_in || skipped;

        let account = if account_done {
            let hint = match (logged_in, name) {
                (true, Some(n)) => format!("Logged in as {n}."),
                (true, None) => "Logged in.".to_string(),
                _ => "Skipped. Connect any time in Settings > Account & Sync.".to_string(),
            };
            onboarding_step(theme, 1, "Connect AniList", Step::Done, hint)
        } else {
            let login = if busy {
                action_button(theme, Icon::User, "Waiting for the browser...", true)
                    .opacity(0.6)
                    .id("onboard-login")
                    .cursor_default()
            } else {
                action_button(theme, Icon::User, "Log in with AniList", true)
                    .id("onboard-login")
                    .on_click(cx.listener(|this, _, _, cx| this.login_in_browser(cx)))
            };
            let actions = step_actions()
                .child(login)
                .child(
                    action_button(theme, Icon::ArrowRight, "Continue without", false)
                        .id("onboard-skip-account")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pages.onboarding_skipped_account = true;
                            cx.notify();
                        })),
                )
                .child(
                    action_button(theme, Icon::Settings, "Other ways", false)
                        .id("onboard-account-settings")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_settings_at(super::settings::SettingsPage::Account, cx)
                        })),
                );
            onboarding_step(
                theme,
                1,
                "Connect AniList",
                Step::Active,
                "Syncs your list both ways. Optional; Seiton works fine without an account.".into(),
            )
            .child(actions)
            .when_some(error, |d, e| {
                d.child(
                    div()
                        .ml(px(38.0))
                        .mt(px(6.0))
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.danger)
                        .child(e),
                )
            })
        };

        let library = if let Some(first) = folders.first() {
            let hint = match folders.len() {
                1 => first.display().to_string(),
                n => format!("{} and {} more", first.display(), n - 1),
            };
            onboarding_step(theme, 2, "Add a library folder", Step::Done, hint)
        } else if account_done {
            onboarding_step(
                theme,
                2,
                "Add a library folder",
                Step::Active,
                "Where your episodes are. Lets Home play the next one in one click.".into(),
            )
            .child(
                step_actions()
                    .child(
                        action_button(theme, Icon::Folder, "Add folder...", true)
                            .id("onboard-add-folder")
                            .on_click(
                                cx.listener(|this, _, _, cx| this.pick_library_folders(true, cx)),
                            ),
                    )
                    .child(
                        action_button(theme, Icon::ArrowRight, "Later", false)
                            .id("onboard-skip-library")
                            .on_click(cx.listener(|this, _, _, cx| this.finish_onboarding(cx))),
                    ),
            )
        } else {
            onboarding_step(
                theme,
                2,
                "Add a library folder",
                Step::Waiting,
                "Where your episodes are. Lets Home play the next one in one click.".into(),
            )
        };

        let mut steps = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .mt(px(20.0))
            .child(account)
            .child(library);
        // Both steps were done elsewhere (Settings), so nothing above finishes the flow.
        if account_done && !folders.is_empty() {
            steps = steps.child(
                step_actions().ml_0().child(
                    action_button(theme, Icon::Check, "Start using Seiton", true)
                        .id("onboard-finish")
                        .on_click(cx.listener(|this, _, _, cx| this.finish_onboarding(cx))),
                ),
            );
        }
        div()
            .max_w(px(560.0))
            .py(px(40.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Welcome to Seiton"),
            )
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child("Two steps and you are ready. Both can be changed later in Settings."),
            )
            .child(steps)
    }

    /// Onboarding is settled for good (#155); Home shows the list from now on.
    pub(crate) fn finish_onboarding(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.settings.onboarded = true;
            s.save_settings();
            cx.notify();
        });
    }
}

/// The page title, the week in one line, and the sync state when there is an account.
/// The Watching rows, newest first, with what the shelves show for each.
fn watch_rows(state: &AppState) -> (Vec<Arc<Row>>, Vec<Watch>) {
    let mut rows: Vec<Arc<Row>> = state.rows_in(ListGroup::Watching).cloned().collect();
    rows.sort_by_key(|r| Reverse(r.entry.updated_at));
    let watching = rows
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
                playing: super::list_library::is_playing(state, id),
            }
        })
        .collect();
    (rows, watching)
}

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
                .child("Home"),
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
        .rounded(px(layout::CONTROL_RADIUS))
        .text_size(ui_size(layout::TEXT_BODY))
        .text_color(fg)
        .cursor_pointer();
    let base = if primary {
        base.bg(white)
            .font_weight(gpui::FontWeight::MEDIUM)
            .hover(|s| s.opacity(0.9))
    } else {
        // A real button over the art, not bare text (R3).
        base.bg(white.opacity(0.20))
            .border_1()
            .border_color(white.opacity(0.38))
            .hover(move |s| s.bg(white.opacity(0.30)).text_color(white))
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
        .rounded(px(layout::CONTROL_RADIUS))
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

/// Where a first-run step stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Waiting,
    Active,
    Done,
}

/// One onboarding step card: number (a tick when done), title and hint. Callers add buttons.
fn onboarding_step(theme: &Theme, n: usize, title: &'static str, step: Step, hint: String) -> Div {
    let badge = div()
        .flex_none()
        .size(px(26.0))
        .rounded(px(layout::MENU_ITEM_RADIUS))
        .flex()
        .items_center()
        .justify_center()
        .text_size(ui_size(layout::TEXT_SMALL))
        .font_weight(gpui::FontWeight::SEMIBOLD);
    let badge = match step {
        Step::Active => badge
            .bg(theme.accent_strong)
            .text_color(theme.on_accent)
            .child(n.to_string()),
        Step::Done => badge
            .bg(ink(0.06))
            .text_color(theme.accent)
            .child(icon(Icon::Check).size(px(14.0))),
        Step::Waiting => badge
            .bg(ink(0.06))
            .text_color(theme.text_muted)
            .child(n.to_string()),
    };
    div()
        .flex()
        .flex_col()
        .p(px(12.0))
        .rounded(px(layout::PANEL_RADIUS))
        .border_1()
        .border_color(if step == Step::Active {
            theme.border_strong
        } else {
            theme.border
        })
        .bg(theme.surface_card)
        .when(step == Step::Waiting, |d| d.opacity(0.6))
        .child(
            div()
                .flex()
                .flex_row()
                .items_start()
                .gap(px(12.0))
                .child(badge)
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
                ),
        )
}

/// The button row of an active step, lined up with the step's title.
fn step_actions() -> Div {
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(6.0))
        .mt(px(10.0))
        .ml(px(38.0))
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
                        .rounded(px(layout::CONTROL_RADIUS))
                        .border_1()
                        .border_dashed()
                        .border_color(theme.border_strong)
                })),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: u32, episode: u32, airing_at: i64) -> AiringRow {
        AiringRow {
            anime_id: AnimeId(id),
            episode,
            airing_at,
        }
    }

    #[test]
    fn airing_soon_keeps_the_next_episode_of_listed_anime_this_week() {
        let now = 1_000_000;
        let day = 86_400;
        let airing = [
            row(1, 6, now + 2 * day),
            row(1, 5, now + 3600),
            row(2, 3, now - 60),      // already aired
            row(3, 1, now + 8 * day), // beyond the week
            row(4, 9, now + day),     // not on the list
            row(5, 2, now + 2 * 3600),
        ];
        let listed = |id: AnimeId| id != AnimeId(4);
        let soon: Vec<(u32, u32)> = airing_soon(&airing, listed, now)
            .iter()
            .map(|a| (a.anime_id.0, a.episode))
            .collect();
        assert_eq!(soon, [(1, 5), (5, 2)]);

        let many: Vec<AiringRow> = (0..20).map(|i| row(i, 1, now + i64::from(i) + 1)).collect();
        assert_eq!(airing_soon(&many, |_| true, now).len(), LINES_LIMIT);
    }
}
