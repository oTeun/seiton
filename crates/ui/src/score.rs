//! Scores on the 3 point smiley system, drawn as coloured faces. `ScoreFormat::format` writes
//! them as `:(`, `:|` and `:)`, also inside longer lines ("Score :) · Completed"); the UI
//! passes such text through [`score_text`].

use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::{Enter, InputState, MoveDown, MoveUp};
use seiton_core::ScoreFormat;

use crate::cut_text::cut_text;
use crate::focus;
use crate::icons::{Icon, icon};
use crate::input::text_input;
use crate::theme::{Theme, layout};
use crate::typography::ui_size;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Smiley {
    Sad,
    Neutral,
    Happy,
}

impl Smiley {
    fn parse(word: &str) -> Option<Self> {
        match word {
            ":(" => Some(Self::Sad),
            ":|" => Some(Self::Neutral),
            ":)" => Some(Self::Happy),
            _ => None,
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Sad => Icon::SmileySad,
            Self::Neutral => Icon::SmileyNeutral,
            Self::Happy => Icon::SmileyHappy,
        }
    }

    fn color(self, theme: &Theme) -> Hsla {
        match self {
            Self::Sad => theme.danger,
            Self::Neutral => theme.warning,
            Self::Happy => theme.success,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    Face(Smiley),
}

/// `text` cut at its smileys. Only a smiley standing alone between spaces counts.
fn parts(text: &str) -> Vec<Part> {
    let mut out = Vec::new();
    let mut run: Vec<&str> = Vec::new();
    let flush = |run: &mut Vec<&str>, out: &mut Vec<Part>| {
        let s = run.join(" ");
        if !s.trim().is_empty() {
            out.push(Part::Text(s.trim().to_owned()));
        }
        run.clear();
    };
    for word in text.split(' ') {
        match Smiley::parse(word) {
            Some(face) => {
                flush(&mut run, &mut out);
                out.push(Part::Face(face));
            }
            None => run.push(word),
        }
    }
    flush(&mut run, &mut out);
    out
}

/// `text` with its smileys as coloured faces. Shows the whole text on hover while it is cut off.
pub fn score_text(theme: &Theme, text: impl Into<SharedString>) -> AnyElement {
    let text = text.into();
    if !text.contains([':']) {
        return cut_text(text).into_any_element();
    }
    let parts = parts(&text);
    if !parts.iter().any(|p| matches!(p, Part::Face(_))) {
        return cut_text(text).into_any_element();
    }
    div()
        .min_w_0()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout::SPACE_XS))
        .children(parts.into_iter().map(|p| {
            match p {
                Part::Text(t) => div()
                    .min_w_0()
                    .overflow_hidden()
                    .child(cut_text(t).tip(text.clone()))
                    .into_any_element(),
                Part::Face(f) => icon(f.icon()).text_color(f.color(theme)).into_any_element(),
            }
        }))
        .into_any_element()
}

/// Key context of a [`score_field`] with text in it: a score is being typed.
pub const SCORE_TYPED: &str = "SeitonScoreTyped";

type SetScore = Rc<dyn Fn(&u8, &mut Window, &mut App)>;

/// The field over the rows of a score menu, for the exact score: 87, or 8.7 (LIST-07). `None`
/// on the systems whose rows are all the scores there are. Enter calls `set` with the internal
/// 0-100 score. The typed text lives while the field is drawn under the same `id`.
pub fn score_field(
    id: impl Into<ElementId>,
    format: ScoreFormat,
    set: impl Fn(&u8, &mut Window, &mut App) + 'static,
) -> Option<ScoreField> {
    Some(ScoreField {
        id: id.into(),
        format,
        range: format.typed_range()?,
        set: Rc::new(set),
    })
}

/// See [`score_field`].
#[derive(IntoElement)]
pub struct ScoreField {
    id: ElementId,
    format: ScoreFormat,
    range: &'static str,
    set: SetScore,
}

impl RenderOnce for ScoreField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            format,
            range,
            set,
        } = self;
        let state = window.use_keyed_state(id, cx, |window, cx| {
            InputState::new(window, cx).placeholder(range)
        });
        let theme = Theme::of(cx);
        let text = state.read(cx).value();
        let invalid = format.parse(&text).is_none();
        text_input(theme, &state)
            .flex_none()
            // Centred, with the text size and inset of the rows below.
            .flex_row()
            .items_center()
            .px(px(layout::SPACE_SM))
            .text_size(ui_size(layout::TEXT_BODY))
            .when(!text.is_empty(), |el| el.key_context(SCORE_TYPED))
            .when(invalid, |el| el.border_color(theme.danger))
            // Taken before the input sees them: it passes Enter on to the page's shortcut and
            // keeps the arrows, which move to the rows here.
            .capture_action(move |_: &Enter, window, cx| {
                cx.stop_propagation();
                let text = state.read(cx).value();
                if !text.trim().is_empty()
                    && let Some(score) = format.parse(&text)
                {
                    set(&score, window, cx);
                }
            })
            .capture_action(|_: &MoveDown, window, cx| {
                cx.stop_propagation();
                focus::step(focus::MENU, true, window, cx);
            })
            .capture_action(|_: &MoveUp, window, cx| {
                cx.stop_propagation();
                focus::step(focus::MENU, false, window, cx);
            })
    }
}

/// The face of a badge label over cover art, where light themes need a lighter tint too.
pub(crate) fn cover_face(theme: &Theme, label: &str) -> Option<AnyElement> {
    let face = Smiley::parse(label)?;
    let color = face.color(theme);
    let color = Hsla {
        l: color.l.max(0.6),
        ..color
    };
    Some(icon(face.icon()).text_color(color).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_smiley_score_has_a_face() {
        for (score, face) in [
            (35, Smiley::Sad),
            (60, Smiley::Neutral),
            (85, Smiley::Happy),
        ] {
            let label = ScoreFormat::Point3.format(score);
            assert_eq!(parts(&label), [Part::Face(face)]);
        }
    }

    #[test]
    fn smileys_inside_a_line() {
        assert_eq!(
            parts("Score :) · Completed"),
            [
                Part::Text("Score".into()),
                Part::Face(Smiley::Happy),
                Part::Text("· Completed".into()),
            ]
        );
        // Part of a word: not a score.
        assert_eq!(parts("Re:(Zero) 8:|"), [Part::Text("Re:(Zero) 8:|".into())]);
    }
}
