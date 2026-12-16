//! The context menu's play entries (LIBR-04/06): Play next episode, and a "Play" submenu
//! that expands in place with Play last episode, Play random episode, an episode picker and
//! Start new rewatch. Also the global play commands (random anime, next of last watched).

use std::sync::Arc;

use gpui::{
    Context, Div, ElementId, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use seiton_core::{AnimeId, ListStatus};
use seiton_mapping::AnimeMapping;
use seiton_matching::THRESHOLD_MATCH;
use seiton_ui::button::btn_ghost;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::menu_row;
use seiton_ui::theme::{Theme, hairline, ink, layout, wash};
use seiton_ui::typography::ui_size;

use crate::shell::Shell;

/// Which parts of the play submenu are open (per anime, so another menu starts closed).
#[derive(Default)]
pub struct PlayMenuState {
    pub open: Option<AnimeId>,
    pub episodes: Option<AnimeId>,
    /// NP-12: the now-playing candidate picker is open.
    pub candidates_open: bool,
    /// Now Playing page: the Details section is expanded.
    pub details_open: bool,
    /// Now Playing page: AniZip episode titles of the anime playing (`None` while loading
    /// or when there is no mapping).
    pub mapping: Option<(AnimeId, Option<Arc<AnimeMapping>>)>,
}

fn row(
    theme: &Theme,
    key: &str,
    glyph: Option<Icon>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<Div> {
    menu_row(theme, false)
        .id(ElementId::from(SharedString::from(format!("menu-{key}"))))
        .child(match glyph {
            Some(g) => icon(g)
                .size(px(14.0))
                .text_color(theme.text_muted)
                .into_any_element(),
            None => div().w(px(14.0)).into_any_element(),
        })
        .child(label.into())
}

/// How likely a candidate is, from its matcher score (#12). The matcher accepts a match at
/// [`THRESHOLD_MATCH`]; user synonyms score infinity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confidence {
    Low,
    Medium,
    High,
    Synonym,
}

impl Confidence {
    pub fn of(score: f64) -> Self {
        if !score.is_finite() {
            Confidence::Synonym
        } else if score >= THRESHOLD_MATCH {
            Confidence::High
        } else if score >= THRESHOLD_MATCH / 2.0 {
            Confidence::Medium
        } else {
            Confidence::Low
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Confidence::Low => "Unlikely",
            Confidence::Medium => "Possible",
            Confidence::High => "Likely",
            Confidence::Synonym => "Your synonym",
        }
    }

    /// Filled bars of the three-bar meter.
    fn bars(self) -> usize {
        match self {
            Confidence::Low => 1,
            Confidence::Medium => 2,
            Confidence::High | Confidence::Synonym => 3,
        }
    }
}

/// Three-bar confidence meter and its label, shown next to a candidate.
pub(super) fn confidence_meter(theme: &Theme, score: f64) -> Div {
    let c = Confidence::of(score);
    div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_end()
                .gap(px(2.0))
                .children((0..3).map(|i| {
                    div()
                        .w(px(3.0))
                        .h(px(5.0 + 3.0 * i as f32))
                        .rounded(px(1.0))
                        .bg(if i < c.bars() {
                            theme.accent_strong
                        } else {
                            ink(0.12)
                        })
                })),
        )
        .child(
            div()
                .w(px(76.0))
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .child(c.label()),
        )
}

impl Shell {
    /// NP-12: the matcher's candidates for unrecognized media, each with a "This is it"
    /// button that sets it as now playing (and learns the parsed title as a synonym).
    /// Shared by the now-playing bar and the Now Playing page.
    pub(crate) fn candidate_rows(
        &mut self,
        theme: &Theme,
        key: &'static str,
        candidates: Vec<(AnimeId, SharedString, f64)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut list = div().flex().flex_col();
        if candidates.is_empty() {
            return list.child(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child("No similar anime on your list. Try \"Search for more\"."),
            );
        }
        let last = candidates.len() - 1;
        for (i, (id, title, score)) in candidates.into_iter().enumerate() {
            list = list.child(
                div()
                    .id((key, i))
                    .group("np-candidate")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(12.0))
                    .py(px(6.0))
                    .when(i < last, |el| el.border_b_1().border_color(hairline(0.05)))
                    .hover(|s| s.bg(wash(0.04)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(ui_size(layout::TEXT_BODY))
                            .child(title),
                    )
                    .child(confidence_meter(theme, score))
                    .child(
                        btn_ghost(theme, "This is it")
                            .flex_none()
                            .py(px(3.0))
                            .id((key, i + 1000))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pages.play.candidates_open = false;
                                this.state.update(cx, |s, cx| s.set_now_playing(id, cx));
                            })),
                    ),
            );
        }
        list
    }

    pub(crate) fn play_menu_items(
        &self,
        theme: &Theme,
        mut card: Div,
        id: AnimeId,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = self.state.read(cx);
        let completed = state
            .row(id)
            .is_some_and(|r| r.entry.status == ListStatus::Completed);
        let available = state.available_episodes(id);
        let open = self.pages.play.open == Some(id);
        let episodes_open = self.pages.play.episodes == Some(id);

        card = card
            .child(
                row(theme, "play-next", Some(Icon::Play), "Play next episode").on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.state.update(cx, |s, cx| s.play_next(id, cx));
                    }),
                ),
            )
            .child(
                row(
                    theme,
                    "play-more",
                    Some(if open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    }),
                    "Play",
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.pages.play.open = if this.pages.play.open == Some(id) {
                        None
                    } else {
                        Some(id)
                    };
                    cx.notify();
                })),
            );
        if !open {
            return card;
        }
        let sub = |key: &str, label: &str| row(theme, key, None, label.to_string()).pl(px(28.0));
        card = card
            .child(
                sub("play-last", "Last episode").on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    this.state.update(cx, |s, cx| s.play_last(id, cx));
                })),
            )
            .child(sub("play-random", "Random episode").on_click(cx.listener(
                move |this, _, _, cx| {
                    this.menu = None;
                    this.state.update(cx, |s, cx| s.play_random_episode(id, cx));
                },
            )))
            .child(
                sub(
                    "play-pick",
                    &format!("Episode... ({} available)", available.len()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.pages.play.episodes = if this.pages.play.episodes == Some(id) {
                        None
                    } else {
                        Some(id)
                    };
                    cx.notify();
                })),
            );
        if episodes_open {
            let mut grid = div()
                .pl(px(28.0))
                .pr(px(8.0))
                .py(px(4.0))
                .max_h(px(160.0))
                .overflow_hidden()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(4.0));
            if available.is_empty() {
                grid = grid.child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_muted)
                        .child("No episodes in the library"),
                );
            }
            for n in available.into_iter().take(120) {
                grid = grid.child(
                    div()
                        .id(ElementId::from(SharedString::from(format!("play-ep-{n}"))))
                        .min_w(px(28.0))
                        .px(px(4.0))
                        .py(px(2.0))
                        .rounded(px(layout::RADIUS_SM))
                        .border_1()
                        .border_color(theme.border)
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .flex()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.element_hover))
                        .child(n.to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.menu = None;
                            this.state.update(cx, |s, cx| s.play_episode(id, n, cx));
                        })),
                );
            }
            card = card.child(grid);
        }
        if completed {
            card = card.child(
                sub("play-rewatch", "Start new rewatch").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.menu = None;
                        this.state.update(cx, |s, cx| s.start_rewatch(id, cx));
                    },
                )),
            );
        }
        card.child(
            sub("play-random-anime", "Random anime (Ctrl+R)").on_click(cx.listener(
                |this, _, _, cx| {
                    this.menu = None;
                    this.state.update(cx, |s, cx| s.play_random_anime(cx));
                },
            )),
        )
        .child(
            sub("play-last-watched", "Next of last watched").on_click(cx.listener(
                |this, _, _, cx| {
                    this.menu = None;
                    this.state
                        .update(cx, |s, cx| s.play_next_of_last_watched(cx));
                },
            )),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confidence_levels() {
        assert_eq!(Confidence::of(f64::INFINITY), Confidence::Synonym);
        assert_eq!(Confidence::of(THRESHOLD_MATCH), Confidence::High);
        assert_eq!(Confidence::of(14.2), Confidence::High);
        assert_eq!(Confidence::of(THRESHOLD_MATCH / 2.0), Confidence::Medium);
        assert_eq!(Confidence::of(0.83), Confidence::Low);
        assert_eq!(Confidence::of(-4.0), Confidence::Low);
        assert_eq!(Confidence::of(0.83).label(), "Unlikely");
    }
}
