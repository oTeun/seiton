//! Episodes of the anime page (issue #2): every episode with its title and air date (AniZip
//! mapping cache), watched and aired state, the library file with a play button, and whether
//! the change that set it has reached AniList.

use gpui::{
    Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use seiton_core::episodes::{Airing, airing, episode_count, episode_pages};
use seiton_core::format::{format_duration_minutes, format_relative_time};
use seiton_core::{Anime, FuzzyDate};
use seiton_store::QueueItem;
use seiton_ui::button::icon_button;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::tabs::{tab, tab_bar};
use seiton_ui::theme::{Theme, hairline, layout};
use seiton_ui::typography::ui_size;

use super::anime::card;
use super::section_title;
use crate::shell::Shell;
use crate::state::AppState;

/// Episodes per range tab: long shows stay fast to draw.
const PAGE_SIZE: u32 = 100;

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

/// The range tab showing the next episode to watch.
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
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(section_title(theme, "Episodes"))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child(summary.join(" · ")),
            );
        if count == 0 {
            return card(theme).child(header).child(
                div()
                    .text_color(theme.text_muted)
                    .child("No episodes are known yet."),
            );
        }

        let pages = episode_pages(count, PAGE_SIZE);
        let current = self
            .pages
            .anime
            .episode_page
            .unwrap_or_else(|| default_page(progress, count))
            .min(pages.len() - 1);
        let (first, last) = pages[current];
        let tabs = (pages.len() > 1).then(|| {
            tab_bar()
                .flex_wrap()
                .children(pages.iter().enumerate().map(|(i, (a, b))| {
                    tab(theme, format!("{a}-{b}"), i == current)
                        .id(("anime-ep-page", i))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pages.anime.episode_page = Some(i);
                            cx.notify();
                        }))
                }))
        });

        let mut list = div().flex().flex_col();
        for n in first..=last {
            let meta = mapping.and_then(|m| m.episode(n));
            let air_date = meta
                .and_then(|m| m.air_date.as_deref())
                .map(FuzzyDate::parse);
            let aired = airing(anime, n, air_date, today);
            let watched = n <= progress;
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

            // Watched up to here / not watched from here (Taiga's episode semantics).
            let mark = div()
                .id(("anime-ep-mark", n as usize))
                .flex_none()
                .size(px(20.0))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .border_1()
                .map(|el| {
                    if watched {
                        el.bg(theme.accent_strong)
                            .border_color(theme.accent_strong)
                            .child(icon(Icon::Check).size(px(12.0)).text_color(theme.on_accent))
                    } else {
                        el.border_color(theme.border_strong)
                    }
                })
                .when(in_list, |el| {
                    el.cursor_pointer()
                        .tooltip(text_tooltip(if watched {
                            "Mark as not watched"
                        } else {
                            "Watched up to here"
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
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
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(color)
                    .child(icon(glyph).size(px(12.0)).text_color(color))
                    .child(label)
            });

            let upcoming = matches!(aired, Airing::Upcoming { .. });
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .py(px(7.0))
                    .border_b_1()
                    .border_color(hairline(0.05))
                    .when(upcoming, |el| el.opacity(0.6))
                    .child(mark)
                    .child(
                        div()
                            .w(px(36.0))
                            .flex_none()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .child(SharedString::from(n.to_string())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().child(title))
                            .when(!caption.is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_size(ui_size(layout::TEXT_SMALL))
                                        .text_color(theme.text_faint)
                                        .child(caption.join(" · ")),
                                )
                            }),
                    )
                    .children(sync_el)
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
                    .child(div().w(px(28.0)).flex_none().when(has_file, |el| {
                        el.child(
                            icon_button(theme, Icon::Play, true)
                                .id(("anime-ep-play", n as usize))
                                .tooltip(text_tooltip("Play from your library"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state.update(cx, |s, cx| s.play_episode(id, n, cx));
                                })),
                        )
                    }))
                    .into_any_element(),
            );
        }
        card(theme).child(header).children(tabs).child(list)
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
    fn the_next_episode_picks_the_range_tab() {
        assert_eq!(default_page(0, 1100), 0);
        assert_eq!(default_page(99, 1100), 0);
        assert_eq!(default_page(100, 1100), 1);
        assert_eq!(default_page(1100, 1100), 10);
        assert_eq!(default_page(5, 0), 0);
    }
}
