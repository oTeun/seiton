//! Episodes of the anime page (issue #2, layout #58): numbered cubes for every episode (or around
//! the current page, for long shows) that play the file or shake when there is none, then the
//! current page with each episode's title and air date (AniZip mapping cache), watched and aired
//! state, the library file with a play button, and whether the change that set it has reached
//! AniList.

use std::f32::consts::PI;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, Context, Div, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use seiton_core::episodes::{Airing, airing, episode_count, episode_pages};
use seiton_core::format::{format_duration_minutes, format_relative_time};
use seiton_core::{Anime, FuzzyDate};
use seiton_store::QueueItem;
use seiton_ui::button::icon_button;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::{Theme, hairline, ink, layout};
use seiton_ui::typography::ui_size;

use super::anime::section_with;
use crate::shell::Shell;
use crate::state::AppState;

/// Episodes per page: long shows stay fast to draw and easy to scan.
const PAGE_SIZE: u32 = 15;
/// Up to this many episodes the strip has a cube per episode; longer shows get cubes for the
/// current page and its neighbours, and one range cube on each side for the rest.
const STRIP_MAX_CUBES: u32 = 60;
/// Size of an episode cube; four-digit numbers make it wider.
const CUBE: f32 = 28.0;
/// The shake of a cube whose episode has no file.
const SHAKE: Duration = Duration::from_millis(360);
/// Up to this many pages the pager is a row of ranges; more get the arrow pager.
const PAGE_CHIPS_MAX: usize = 8;

/// Sync state of one episode's watched mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EpisodeSync {
    Synced,
    Waiting,
    Sending,
    Failed,
}

fn episode_sync(queued: Option<&QueueItem>, n: u32) -> EpisodeSync {
    match queued {
        Some(q) if q.pending_episodes().is_some_and(|r| r.contains(&n)) => {
            if q.in_flight {
                EpisodeSync::Sending
            } else if q.last_error.is_some() {
                EpisodeSync::Failed
            } else {
                EpisodeSync::Waiting
            }
        }
        _ => EpisodeSync::Synced,
    }
}

/// The cubes the strip draws as episode ranges: one per episode, or for long shows the
/// episodes of `current` and its neighbouring pages between two ranges that open a page.
fn strip_cubes(count: u32, current: usize) -> Vec<(u32, u32)> {
    if count <= STRIP_MAX_CUBES {
        return (1..=count).map(|n| (n, n)).collect();
    }
    let pages = episode_pages(count, PAGE_SIZE);
    let current = current.min(pages.len() - 1);
    let from = current.saturating_sub(1);
    let to = (current + 1).min(pages.len() - 1);
    let mut cubes = Vec::new();
    if from > 0 {
        cubes.push((1, pages[from - 1].1));
    }
    cubes.extend((pages[from].0..=pages[to].1).map(|n| (n, n)));
    if to + 1 < pages.len() {
        cubes.push((pages[to + 1].0, count));
    }
    cubes
}

/// The page a cube opens: the one holding its last episode for the left range, so it steps back
/// one page like the right range steps forward.
fn cube_page((a, b): (u32, u32)) -> usize {
    let n = if a == 1 { b } else { a };
    ((n - 1) / PAGE_SIZE) as usize
}

/// Horizontal offset of a shaking cube at `t` (0..1): three damped swings of up to 4 px.
fn shake_offset(t: f32) -> f32 {
    4.0 * (1.0 - t) * (t * 6.0 * PI).sin()
}

/// The page showing the next episode to watch.
fn default_page(progress: u32, count: u32) -> usize {
    let next = (progress + 1).clamp(1, count.max(1));
    ((next - 1) / PAGE_SIZE) as usize
}

impl Shell {
    pub(super) fn anime_episodes(
        &mut self,
        theme: &Theme,
        anime: &Anime,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = anime.id;
        let state = self.state.read(cx);
        let row = state.row(id).cloned();
        let in_list = row.is_some();
        let progress = row.as_ref().map_or(0, |r| r.entry.progress);
        let available: Vec<u32> = state
            .library
            .as_ref()
            .map(|l| l.episodes(id).to_vec())
            .unwrap_or_default();
        let queued = in_list
            .then(|| state.services.store.queue_item(id).ok().flatten())
            .flatten();
        let mapping = self.pages.anime.mapping_for(id);
        let known = mapping
            .map_or(0, |m| m.main_episode_count())
            .max(available.iter().copied().max().unwrap_or(0));
        let count = episode_count(anime, progress, known);
        let now = AppState::now();
        let today = AppState::today();

        let mut summary = vec![format!("{progress} of {count} watched")];
        if !available.is_empty() {
            summary.push(format!("{} in your library", available.len()));
        }
        let summary = div()
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_faint)
            .child(summary.join(" · "));
        if count == 0 {
            return section_with(theme, "Episodes", summary).child(
                div()
                    .text_color(theme.text_muted)
                    .child("No episodes are known yet."),
            );
        }

        let pages = episode_pages(count, PAGE_SIZE);
        let up_next = default_page(progress, count);
        let current = self
            .pages
            .anime
            .episode_page
            .unwrap_or(up_next)
            .min(pages.len() - 1);
        let (first, last) = pages[current];
        let pager = (pages.len() > 1).then(|| {
            if pages.len() <= PAGE_CHIPS_MAX {
                self.episode_page_chips(theme, current, &pages, up_next, cx)
            } else {
                self.episode_pager(theme, current, &pages, up_next, cx)
            }
        });
        let next_episode = (in_list && progress < count).then_some(progress + 1);
        let air_date = |n: u32| {
            mapping
                .and_then(|m| m.episode(n))
                .and_then(|m| m.air_date.as_deref())
                .map(FuzzyDate::parse)
        };

        // One cube per episode: up next, watched, in the library, aired or upcoming by colour.
        // Clicking plays the file, or shakes the cube when there is none. Ranges on long shows
        // open their page.
        let accent = theme.accent;
        let shake = self.pages.anime.episode_shake;
        let mut strip = div().flex().flex_row().flex_wrap().gap(px(4.0));
        for (a, b) in strip_cubes(count, current) {
            let single = a == b;
            let watched = in_list && b <= progress;
            let is_next = next_episode.is_some_and(|n| (a..=b).contains(&n));
            let has_file = available.iter().any(|n| (a..=b).contains(n));
            let upcoming = matches!(
                airing(anime, a, air_date(a), today),
                Airing::Upcoming { .. }
            );
            let tip = if single {
                match mapping
                    .and_then(|m| m.episode(a))
                    .and_then(|m| m.best_title())
                {
                    Some(title) => format!("Episode {a}: {title}"),
                    None => format!("Episode {a}"),
                }
            } else {
                format!("Episodes {a}-{b}")
            };
            let page = cube_page((a, b));
            let cube = div()
                .id(("anime-ep-cube", a as usize))
                .h(px(CUBE))
                .min_w(px(CUBE))
                .px(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.0))
                .text_size(ui_size(layout::TEXT_SMALL))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .cursor_pointer()
                .map(|el| {
                    if is_next {
                        el.bg(theme.solid).text_color(theme.on_solid)
                    } else if watched {
                        el.bg(accent).text_color(theme.on_accent)
                    } else if has_file {
                        el.border_1()
                            .border_color(accent.opacity(0.6))
                            .text_color(theme.text)
                    } else if upcoming {
                        el.bg(ink(0.04)).text_color(theme.text_faint)
                    } else {
                        el.bg(ink(0.14)).text_color(theme.text_muted)
                    }
                })
                .hover(|s| s.opacity(0.8))
                .child(if single {
                    a.to_string()
                } else {
                    format!("{a}-{b}")
                })
                .tooltip(text_tooltip(tip))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !single {
                        this.pages.anime.episode_page = Some(page);
                    } else if has_file {
                        this.state.update(cx, |s, cx| s.play_episode(id, a, cx));
                    } else {
                        // A new key per click restarts the animation.
                        let key = this.pages.anime.episode_shake.map_or(0, |(_, k)| k + 1);
                        this.pages.anime.episode_shake = Some((a, key));
                    }
                    cx.notify();
                }));
            // The last shaken cube keeps its wrapper after the shake settles: dropping it would
            // change the cube's element id between mouse down and up and lose the click.
            strip = strip.child(match shake {
                Some((n, key)) if single && n == a => cube
                    .with_animation(("anime-ep-shake", key), Animation::new(SHAKE), |el, t| {
                        el.relative().left(px(shake_offset(t)))
                    })
                    .into_any_element(),
                _ => cube.into_any_element(),
            });
        }
        let mut list = div()
            .flex()
            .flex_col()
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .overflow_hidden();
        for n in first..=last {
            let meta = mapping.and_then(|m| m.episode(n));
            let air_date = air_date(n);
            let aired = airing(anime, n, air_date, today);
            let watched = n <= progress;
            let is_next = next_episode == Some(n);
            let sync = if in_list {
                episode_sync(queued.as_ref(), n)
            } else {
                EpisodeSync::Synced
            };
            let title = meta
                .and_then(|m| m.best_title())
                .map_or_else(|| format!("Episode {n}"), str::to_owned);
            let mut caption: Vec<String> = Vec::new();
            match aired {
                Airing::Upcoming { at: Some(at) } => {
                    caption.push(format!("Airs {}", format_relative_time(at, now, "")));
                }
                Airing::Upcoming { at: None } => caption.push("Not aired yet".into()),
                Airing::Aired | Airing::Unknown => {
                    if let Some(d) = air_date.filter(|d| !d.is_empty()) {
                        caption.push(d.display(""));
                    }
                }
            }
            if let Some(len) = meta.map(|m| m.length).filter(|l| *l > 0) {
                caption.push(format_duration_minutes(len, ""));
            }
            let has_file = available.contains(&n);

            // The number tile is the watched toggle: watched up to here / not watched from
            // here (Taiga's episode semantics).
            let tile = div()
                .id(("anime-ep-mark", n as usize))
                .flex_none()
                .size(px(30.0))
                .rounded(px(7.0))
                .flex()
                .items_center()
                .justify_center()
                .border_1()
                .text_size(ui_size(layout::TEXT_BODY))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .map(|el| {
                    if watched {
                        el.bg(theme.accent_strong)
                            .border_color(theme.accent_strong)
                            .text_color(theme.on_accent)
                    } else {
                        el.bg(ink(0.04))
                            .border_color(hairline(0.08))
                            .text_color(theme.text_muted)
                    }
                })
                .child(SharedString::from(n.to_string()))
                .when(in_list, |el| {
                    el.cursor_pointer()
                        .hover(move |s| s.border_color(accent))
                        .tooltip(text_tooltip(if watched {
                            "Mark as not watched"
                        } else {
                            "Watched up to here"
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            // Stay on this page even when the next episode moves off it.
                            this.pages.anime.episode_page = Some(current);
                            let to = if watched { n - 1 } else { n };
                            this.state.update(cx, |s, cx| s.set_episode(id, to, cx));
                        }))
                });

            let sync_badge = match sync {
                EpisodeSync::Synced => None,
                EpisodeSync::Waiting => Some((Icon::Cloud, theme.text_muted, "Not on AniList yet")),
                EpisodeSync::Sending => Some((Icon::Sync, theme.text_muted, "Sending to AniList")),
                EpisodeSync::Failed => {
                    Some((Icon::Warning, theme.warning, "AniList update failed"))
                }
            };
            let sync_el = sync_badge.map(|(glyph, color, label)| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .text_color(color)
                    .child(icon(glyph).size(px(12.0)).text_color(color))
                    .child(label)
            });
            let next_chip = is_next.then(|| {
                div()
                    .text_size(ui_size(layout::TEXT_TINY))
                    .text_color(theme.accent)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(SharedString::from(seiton_ui::menu::tracked_upper(
                        "Up next",
                    )))
            });

            let upcoming = matches!(aired, Airing::Upcoming { .. });
            list = list.child(
                div()
                    .relative()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .pl(px(12.0))
                    .pr(px(14.0))
                    .py(px(10.0))
                    .when(n != first, |el| el.border_t_1().border_color(theme.border))
                    .when(is_next, |el| el.bg(accent.opacity(0.08)))
                    .hover(|s| s.bg(ink(0.04)))
                    .when(upcoming, |el| el.opacity(0.55))
                    .when(is_next, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(px(2.0))
                                .bg(accent),
                        )
                    })
                    .child(tile)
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
                                    .text_size(ui_size(layout::TEXT_BODY))
                                    .font_weight(if is_next {
                                        gpui::FontWeight::SEMIBOLD
                                    } else {
                                        gpui::FontWeight::MEDIUM
                                    })
                                    .text_color(if watched && !is_next {
                                        theme.text_muted
                                    } else {
                                        theme.text
                                    })
                                    .child(title),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(8.0))
                                    .text_size(ui_size(layout::TEXT_SMALL))
                                    .text_color(theme.text_faint)
                                    .children(next_chip)
                                    .when(!caption.is_empty(), |el| el.child(caption.join(" · ")))
                                    .children(sync_el),
                            ),
                    )
                    .when(sync == EpisodeSync::Failed, |el| {
                        el.child(
                            seiton_ui::button::btn_ghost(theme, "Retry")
                                .id(("anime-ep-retry", n as usize))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state.read(cx).services.sync.retry_now(id);
                                    cx.notify();
                                })),
                        )
                    })
                    .when(has_file, |el| {
                        el.child(
                            div()
                                .id(("anime-ep-play", n as usize))
                                .flex_none()
                                .size(px(28.0))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .border_1()
                                .cursor_pointer()
                                .map(|el| {
                                    if is_next {
                                        el.bg(theme.solid).border_color(theme.solid)
                                    } else {
                                        el.border_color(theme.border_strong)
                                    }
                                })
                                .hover(|s| s.opacity(0.85))
                                .child(icon(Icon::Play).size(px(12.0)).text_color(if is_next {
                                    theme.on_solid
                                } else {
                                    theme.text_muted
                                }))
                                .tooltip(text_tooltip("Play from your library"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state.update(cx, |s, cx| s.play_episode(id, n, cx));
                                })),
                        )
                    })
                    .into_any_element(),
            );
        }
        section_with(theme, "Episodes", summary)
            .child(strip)
            .children(pager)
            .child(list)
    }

    /// Short shows: a row of page ranges, and back to the next episode.
    fn episode_page_chips(
        &self,
        theme: &Theme,
        current: usize,
        pages: &[(u32, u32)],
        up_next: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let (muted, text) = (theme.text_muted, theme.text);
        let mut chips = Vec::with_capacity(pages.len());
        for (i, &(a, b)) in pages.iter().enumerate() {
            chips.push(
                div()
                    .id(("anime-ep-page", i))
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(layout::CONTROL_RADIUS))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .cursor_pointer()
                    .map(|el| {
                        if i == current {
                            el.bg(ink(0.10)).text_color(text)
                        } else {
                            el.text_color(muted)
                        }
                    })
                    .hover(move |s| s.bg(ink(0.06)).text_color(text))
                    .child(format!("{a}-{b}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pages.anime.episode_page = Some(i);
                        cx.notify();
                    })),
            );
        }
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            .children(chips)
            .child(div().flex_1())
            .when(current != up_next, |el| {
                el.child(
                    seiton_ui::button::btn_ghost(theme, "Go to next episode")
                        .id("anime-ep-up-next")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pages.anime.episode_page = Some(up_next);
                            cx.notify();
                        })),
                )
            })
    }

    /// Page through long shows: first/previous/next/last, and back to the next episode.
    fn episode_pager(
        &self,
        theme: &Theme,
        current: usize,
        pages: &[(u32, u32)],
        up_next: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let last_page = pages.len() - 1;
        let (first, last) = pages[current];
        let go =
            |key: &'static str, glyph: Icon, to: usize, enabled: bool, cx: &mut Context<Self>| {
                icon_button(theme, glyph, enabled)
                    .id(key)
                    .size(px(28.0))
                    .when(enabled, |el| {
                        el.on_click(cx.listener(move |this, _, _, cx| {
                            this.pages.anime.episode_page = Some(to);
                            cx.notify();
                        }))
                    })
            };
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .pt(px(4.0))
            .child(go("anime-ep-first", Icon::ArrowLeft, 0, current > 0, cx))
            .child(go(
                "anime-ep-prev",
                Icon::ChevronLeft,
                current.saturating_sub(1),
                current > 0,
                cx,
            ))
            .child(
                div()
                    .min_w(px(150.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_BODY))
                            .child(format!("Episodes {first}-{last}")),
                    )
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .child(format!("Page {} of {}", current + 1, pages.len())),
                    ),
            )
            .child(go(
                "anime-ep-next",
                Icon::ChevronRight,
                (current + 1).min(last_page),
                current < last_page,
                cx,
            ))
            .child(go(
                "anime-ep-last",
                Icon::ArrowRight,
                last_page,
                current < last_page,
                cx,
            ))
            .when(current != up_next, |el| {
                el.child(
                    seiton_ui::button::btn_ghost(theme, "Go to next episode")
                        .id("anime-ep-up-next")
                        .ml(px(8.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pages.anime.episode_page = Some(up_next);
                            cx.notify();
                        })),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_core::{AnimeId, DirtyFields, EntryPatch};
    use seiton_store::QueueAction;

    fn queued(base: u32, progress: u32) -> QueueItem {
        QueueItem {
            id: 1,
            anime_id: AnimeId(1),
            action: QueueAction::Update,
            dirty: DirtyFields::PROGRESS,
            patch: EntryPatch {
                progress: Some(progress),
                ..Default::default()
            },
            created_at: 0,
            updated_at: 0,
            attempts: 0,
            last_error: None,
            next_attempt_at: 0,
            in_flight: false,
            in_flight_action: None,
            base_progress: Some(base),
        }
    }

    #[test]
    fn only_episodes_of_the_queued_change_are_pending() {
        let mut q = queued(3, 5);
        assert_eq!(episode_sync(Some(&q), 3), EpisodeSync::Synced);
        assert_eq!(episode_sync(Some(&q), 4), EpisodeSync::Waiting);
        assert_eq!(episode_sync(Some(&q), 5), EpisodeSync::Waiting);
        assert_eq!(episode_sync(None, 5), EpisodeSync::Synced);
        q.last_error = Some("offline".into());
        assert_eq!(episode_sync(Some(&q), 5), EpisodeSync::Failed);
        q.in_flight = true;
        assert_eq!(episode_sync(Some(&q), 5), EpisodeSync::Sending);
    }

    #[test]
    fn long_shows_get_cubes_around_the_current_page() {
        assert_eq!(strip_cubes(0, 0), vec![]);
        assert_eq!(strip_cubes(3, 0), vec![(1, 1), (2, 2), (3, 3)]);
        assert_eq!(strip_cubes(60, 3).len(), 60);
        // First page: episodes 1-30, then the rest as one range.
        let first = strip_cubes(1100, 0);
        assert_eq!(first.len(), 31);
        assert_eq!(
            (first[0], first[29], first[30]),
            ((1, 1), (30, 30), (31, 1100))
        );
        // Page 391-405: 376-420 between two ranges.
        let middle = strip_cubes(1100, 26);
        assert_eq!(middle.len(), 47);
        assert_eq!((middle[0], middle[1]), ((1, 375), (376, 376)));
        assert_eq!((middle[45], middle[46]), ((420, 420), (421, 1100)));
        // Last page (1096-1100): 1081-1100 after one range, and a page past the end clamps.
        let last = strip_cubes(1100, 73);
        assert_eq!(
            (last[0], last[1], last.len()),
            ((1, 1080), (1081, 1081), 21)
        );
        assert_eq!(strip_cubes(1100, 99), last);
    }

    #[test]
    fn range_cubes_open_the_neighbouring_page() {
        // Page 391-405 (26) shows 376-420: the ranges open 361-375 (24) and 421-435 (28).
        let middle = strip_cubes(1100, 26);
        assert_eq!(cube_page(middle[0]), 24);
        assert_eq!(cube_page(middle[46]), 28);
        assert_eq!(cube_page((1, 1)), 0);
        assert_eq!(cube_page((16, 16)), 1);
    }

    #[test]
    fn the_shake_settles() {
        assert_eq!(shake_offset(0.0), 0.0);
        assert!(shake_offset(1.0 / 12.0) > 3.0);
        assert!(shake_offset(1.0).abs() < 1e-5);
    }

    #[test]
    fn the_next_episode_picks_the_page() {
        assert_eq!(default_page(0, 1100), 0);
        assert_eq!(default_page(14, 1100), 0);
        assert_eq!(default_page(15, 1100), 1);
        // One Piece at episode 400: the next one, 401, is on the page of 391-405.
        assert_eq!(default_page(400, 1100), 26);
        assert_eq!(episode_pages(1100, PAGE_SIZE)[26], (391, 405));
        assert_eq!(default_page(1100, 1100), 73);
        assert_eq!(default_page(5, 0), 0);
    }
}
