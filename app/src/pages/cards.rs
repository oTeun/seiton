//! Builders from app state to the shared card, row and details models of `seiton_ui::anime`
//! (#109), the slots the app wires (Play pill, checkbox, episode steppers) and the lazy hover
//! preview (#110). Pages call these instead of drawing their own cards.

use std::rc::Rc;

use chrono::{Local, TimeZone as _};
use gpui::{
    AnyElement, App, Context, ElementId, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use seiton_core::format::{airing_status_name, format_name, strip_html};
use seiton_core::preview::{PreviewEntry, compact_count, episodes_label, preview, score_of};
use seiton_core::{Anime, AnimeId, ListGroup};
use seiton_ui::anime::{
    AnimeCardModel, AnimeDetailsModel, AnimeRowModel, CardSlots, ItemState, PreviewFn,
    ProgressModel, ROW_H, anime_card, checkbox, episode_button, play_pill,
};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::Theme;

use super::anime_item::{Collection, ItemHost, ItemScope};
use super::list_library::{
    highlight_row, is_next_available, is_next_new, is_playing, progress_segments,
};
use crate::shell::Shell;
use crate::state::{AppState, Row};

/// Longest synopsis on a details tile, in bytes.
const SYNOPSIS_MAX: usize = 300;

/// What the foot of a card's cover shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Foot {
    /// The Anime List: progress always, no status (the tab says it).
    Progress,
    /// Elsewhere: the list status, with progress where it counts (Watching, Paused, Dropped).
    Status,
}

/// How a page wants its cards.
#[derive(Clone)]
pub(crate) struct CardSpec {
    /// Element id prefix, unique on the page.
    pub key: &'static str,
    pub width: f32,
    pub caption: SharedString,
    pub foot: Foot,
    /// Episode -/+ on the foot (LIST-06), for entries in the list.
    pub steps: bool,
}

/// Share of a progress bar without library data: an unknown total shows 0.8 (LIST-05).
fn plain_ratio(progress: u32, total: Option<u32>) -> f32 {
    match total {
        Some(t) if t > 0 => (progress as f32 / t as f32).min(1.0),
        _ if progress > 0 => 0.8,
        _ => 0.0,
    }
}

/// The progress bar of a list entry (LIST-11): watched, aired and on disk.
pub(crate) fn progress_model(state: &AppState, row: &Row) -> ProgressModel {
    let total = row.anime.total_episodes();
    let label: SharedString = format!(
        "{} / {}",
        row.entry.progress,
        total.map_or("?".to_string(), |t| t.to_string())
    )
    .into();
    match progress_segments(state, row) {
        Some(s) => ProgressModel {
            watched: s.watched,
            aired: s.aired,
            available: s.available,
            label,
        },
        None => ProgressModel {
            watched: plain_ratio(row.entry.progress, total),
            label,
            ..Default::default()
        },
    }
}

/// Progress means something next to these statuses.
fn progress_counts(group: ListGroup) -> bool {
    matches!(
        group,
        ListGroup::Watching | ListGroup::Paused | ListGroup::Dropped
    )
}

/// The cover carries the user's score: completed and scored, on every page with cards.
pub(crate) fn shows_score_badge(row: &Row) -> bool {
    row.entry.status.group() == ListGroup::Completed && row.entry.score > 0
}

/// "Ep 10 · Fri" for the next episode in local time, when it is still ahead.
pub(crate) fn next_episode_day(a: &Anime, now: i64) -> Option<String> {
    let next = a.next_airing.filter(|n| n.airing_at > now)?;
    let day = Local
        .timestamp_opt(next.airing_at, 0)
        .single()
        .map(|d| d.format("%a").to_string())?;
    Some(format!("Ep {} \u{b7} {day}", next.episode))
}

/// The synopsis of a details tile: plain text cut to [`SYNOPSIS_MAX`].
fn synopsis(a: &Anime) -> String {
    let mut text = strip_html(&a.description);
    if text.len() > SYNOPSIS_MAX {
        let cut = (0..=SYNOPSIS_MAX)
            .rev()
            .find(|i| text.is_char_boundary(*i))
            .unwrap_or(0);
        text.truncate(cut);
        text.push('\u{2026}');
    }
    text
}

impl Shell {
    /// Any anime the app knows: the list, the shown search results and season (from the
    /// collection page), the All airing rows and the anime page.
    pub(crate) fn shell_anime(&self, id: AnimeId, cx: &App) -> Option<Anime> {
        self.state
            .read(cx)
            .row(id)
            .map(|r| r.anime.clone())
            .or_else(|| self.collections.read(cx).page_anime(id))
            .or_else(|| self.schedule.read(cx).anime(id))
            .or_else(|| self.anime.read(cx).anime(id))
    }
}

/// Cards, rows and details tiles from app state, for any [`ItemHost`] (#302).
pub(crate) trait CardHost: ItemHost {
    /// Selection and focus of `id` where it is drawn.
    fn item_state(&self, id: AnimeId, scope: ItemScope) -> ItemState {
        match scope {
            ItemScope::In(c) => {
                let sel = self.items().selection(c);
                ItemState {
                    selected: self.item_highlighted(id, c),
                    checked: sel.contains(id),
                    selecting: !sel.is_empty(),
                    focused: self.items().keyboard && self.focused_item() == Some(id),
                }
            }
            ItemScope::Plain => ItemState {
                selected: self.menu_anime() == Some(id),
                ..Default::default()
            },
        }
    }

    /// The hover preview of `id` (#110), built only when it opens. Hidden while a context
    /// menu is open or something is being dragged.
    fn preview_fn(&self, id: AnimeId, cx: &Context<Self>) -> PreviewFn {
        let host = cx.weak_entity();
        Rc::new(move |cx: &mut App| {
            if cx.has_active_drag() {
                return None;
            }
            let host = host.upgrade()?;
            let this = host.read(cx);
            if this.previews_blocked() {
                return None;
            }
            let anime = this.find_anime(id, cx)?;
            let state = this.app_state().read(cx);
            let row = state.row(id);
            let title = row.map_or_else(|| state.title_of(&anime), |r| r.title.clone());
            let entry = row.map(|r| PreviewEntry {
                status: r.entry.status,
                progress: r.entry.progress,
                score: r.entry.score,
                score_format: state.score_format(),
                next_on_disk: is_next_available(state, r),
                waiting: state.queued.contains(&id),
            });
            let now = AppState::now();
            Some(preview(
                &anime,
                &title,
                entry.as_ref(),
                now,
                &seiton_core::jst_today(now),
            ))
        })
    }

    /// "Play N" (LIST-12): plays the next episode without opening the item.
    fn play_slot(
        button: gpui::Div,
        key: &'static str,
        id: AnimeId,
        next: u32,
        tip: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        button
            .id(ElementId::NamedInteger(key.into(), id.0 as u64))
            .when(tip, |el| {
                el.tooltip(text_tooltip(format!("Play episode {next}")))
            })
            .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                cx.stop_propagation();
                this.app_state().update(cx, |s, cx| s.play_next(id, cx));
            }))
            .into_any_element()
    }

    /// The selection checkbox of an item: like Ctrl+click (#104). `on_cover` darkens an
    /// empty box over cover art.
    fn check_slot(
        theme: &Theme,
        id: AnimeId,
        c: Collection,
        checked: bool,
        on_cover: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(ElementId::NamedInteger("check".into(), id.0 as u64))
            .cursor_pointer()
            .child(
                checkbox(theme, checked, false).when(on_cover && !checked, |el| {
                    el.bg(gpui::black().opacity(0.35))
                }),
            )
            .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                cx.stop_propagation();
                this.item_check(id, c, cx);
            }))
            .into_any_element()
    }

    /// Episode -1/+1 on a card's foot (LIST-06).
    fn card_steps(id: AnimeId, cx: &mut Context<Self>) -> AnyElement {
        let step = |glyph: Icon, delta: i32, cx: &mut Context<Self>| {
            div()
                .id(ElementId::NamedInteger(
                    if delta < 0 { "card-dec" } else { "card-inc" }.into(),
                    id.0 as u64,
                ))
                .size(px(20.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(seiton_ui::theme::layout::RADIUS_SM))
                .cursor_pointer()
                .bg(gpui::white().opacity(0.16))
                .hover(|s| s.bg(gpui::white().opacity(0.28)))
                .child(icon(glyph).size(px(10.0)).text_color(gpui::white()))
                .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                    cx.stop_propagation();
                    this.app_state()
                        .update(cx, |s, cx| s.increment(id, delta, cx));
                }))
        };
        div()
            .flex()
            .flex_row()
            .gap(px(2.0))
            .child(step(Icon::Minus, -1, cx))
            .child(step(Icon::Plus, 1, cx))
            .into_any_element()
    }

    /// The card model of `anime` drawn in `scope`.
    fn card_model(
        &mut self,
        anime: &Anime,
        spec: &CardSpec,
        scope: ItemScope,
        cx: &mut Context<Self>,
    ) -> AnimeCardModel {
        let id = anime.id;
        let poster = crate::posters::poster_for(self.app_state(), anime, cx);
        let item = self.item_state(id, scope);
        let state = self.app_state().read(cx);
        let row = state.row(id);
        let title = row.map_or_else(|| state.title_of(anime), |r| r.title.clone());
        let group = row.map(|r| r.entry.status.group());
        let progress = row
            .filter(|r| spec.foot == Foot::Progress || progress_counts(r.entry.status.group()))
            .map(|r| progress_model(state, r));
        AnimeCardModel {
            id,
            key: spec.key,
            title,
            poster,
            caption: spec.caption.clone(),
            list: group.filter(|_| spec.foot == Foot::Status),
            progress,
            score: row
                .filter(|r| shows_score_badge(r))
                .map(|r| (state.score_format(), r.entry.score)),
            new: row.is_some_and(|r| highlight_row(state, r)),
            fresh: row.is_some_and(|r| is_next_new(state, r)),
            playing: is_playing(state, id),
            waiting: state.queued.contains(&id),
            flash: state.edit_flash(id),
            state: item,
            width: spec.width,
        }
    }

    /// A whole card: model, Play pill, checkbox, steppers, preview and the click rules.
    fn anime_card_item(
        &mut self,
        theme: &Theme,
        anime: &Anime,
        spec: &CardSpec,
        scope: ItemScope,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = anime.id;
        let m = self.card_model(anime, spec, scope, cx);
        let next = self
            .app_state()
            .read(cx)
            .row(id)
            .map(|r| r.entry.progress + 1);
        let always_show_play = matches!(scope, ItemScope::In(Collection::List));
        let slots = CardSlots {
            always_show_play,
            play: next.filter(|_| m.new).map(|ep| {
                let button = if always_show_play {
                    episode_button(theme, ep, m.fresh)
                } else {
                    play_pill(theme, ep)
                };
                Self::play_slot(button, "card-play", id, ep, always_show_play, cx)
            }),
            check: match scope {
                ItemScope::In(c) => Some(Self::check_slot(theme, id, c, m.state.checked, true, cx)),
                ItemScope::Plain => None,
            },
            steps: (spec.steps && next.is_some()).then(|| Self::card_steps(id, cx)),
            preview: Some(self.preview_fn(id, cx)),
        };
        Self::item_events(anime_card(theme, &m, slots), id, scope, cx).into_any_element()
    }

    /// The fixed lead of a table row for `anime`.
    fn row_model(
        &mut self,
        anime: &Anime,
        key: &'static str,
        scope: ItemScope,
        pad: (f32, f32),
        cx: &mut Context<Self>,
    ) -> AnimeRowModel {
        let id = anime.id;
        let poster = crate::posters::poster_for(self.app_state(), anime, cx);
        let state = self.item_state(id, scope);
        let app = self.app_state().read(cx);
        AnimeRowModel {
            id,
            key,
            title: app
                .row(id)
                .map_or_else(|| app.title_of(anime), |r| r.title.clone()),
            poster,
            playing: is_playing(app, id),
            state,
            pad_left: pad.0,
            pad_right: pad.1,
            height: ROW_H,
        }
    }

    /// The details tile model (SEAS-04).
    fn details_model(
        &mut self,
        anime: &Anime,
        key: &'static str,
        scope: ItemScope,
        cx: &mut Context<Self>,
    ) -> AnimeDetailsModel {
        let a = anime;
        let id = a.id;
        let poster = crate::posters::poster_for(self.app_state(), a, cx);
        let state = self.item_state(id, scope);
        let app = self.app_state().read(cx);
        let now = AppState::now();
        let today = seiton_core::jst_today(now);
        let meta = [
            a.format
                .map(|f| format_name(Some(f)).to_string())
                .unwrap_or_default(),
            episodes_label(a),
            next_episode_day(a, now)
                .unwrap_or_else(|| airing_status_name(Some(a.airing_status(&today))).to_string()),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" \u{b7} ");
        let mut foot = a.genres.join(", ");
        if let Some(studio) = a.studios.first() {
            if !foot.is_empty() {
                foot.push_str(" \u{b7} ");
            }
            foot.push_str(studio);
        }
        let score = score_of(a);
        let score = (score > 0).then(|| {
            let mut s = format!("{score}%");
            if let Some(p) = a.popularity.filter(|p| *p > 0) {
                let noun = if p == 1 { "user" } else { "users" };
                s.push_str(&format!(" \u{b7} {} {noun}", compact_count(p)));
            }
            SharedString::from(s)
        });
        let row = app.row(id);
        AnimeDetailsModel {
            id,
            key,
            title: row.map_or_else(|| app.title_of(a), |r| r.title.clone()),
            poster,
            score,
            meta: meta.into(),
            synopsis: synopsis(a).into(),
            foot: foot.into(),
            list: row.map(|r| r.entry.status.group()),
            state,
        }
    }
}

impl<V: ItemHost> CardHost for V {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_ratios() {
        assert_eq!(plain_ratio(6, Some(12)), 0.5);
        assert_eq!(plain_ratio(20, Some(12)), 1.0);
        assert_eq!(plain_ratio(3, None), 0.8);
        assert_eq!(plain_ratio(0, None), 0.0);
    }

    #[test]
    fn synopsis_is_cut_on_a_char_boundary() {
        let mut a = Anime::new(AnimeId(1));
        a.description = "é".repeat(400);
        let s = synopsis(&a);
        assert!(s.ends_with('\u{2026}'));
        assert!(s.len() <= SYNOPSIS_MAX + '\u{2026}'.len_utf8());
    }
}
