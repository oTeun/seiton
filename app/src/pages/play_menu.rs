//! Now Playing helpers: the page's open sections and the candidate picker for unrecognized
//! media (NP-12) with its confidence meter. The context menu's single Play entry is in
//! `pages/mod.rs` (#303).

use std::sync::Arc;

use gpui::{
    Context, Div, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use seiton_core::AnimeId;
use seiton_mapping::AnimeMapping;
use seiton_matching::THRESHOLD_MATCH;
use seiton_ui::button::btn_ghost;
use seiton_ui::theme::{Theme, hairline, ink, layout, wash};
use seiton_ui::typography::ui_size;

use crate::shell::Shell;

/// Open parts of the Now Playing page and its candidate picker.
#[derive(Default)]
pub struct PlayMenuState {
    /// NP-12: the now-playing candidate picker is open.
    pub candidates_open: bool,
    /// Now Playing page: the Details section is expanded.
    pub details_open: bool,
    /// Now Playing page: AniZip episode titles of the anime playing (`None` while loading
    /// or when there is no mapping).
    pub mapping: Option<(AnimeId, Option<Arc<AnimeMapping>>)>,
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
