//! Scores on the 3 point smiley system, drawn as coloured faces. `ScoreFormat::format` writes
//! them as `:(`, `:|` and `:)`, also inside longer lines ("Score :) · Completed"); the UI
//! passes such text through [`score_text`].

use gpui::{
    AnyElement, Hsla, IntoElement as _, ParentElement as _, SharedString, Styled as _, div, px,
};

use crate::cut_text::cut_text;
use crate::icons::{Icon, icon};
use crate::theme::{Theme, layout};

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
    use seiton_core::ScoreFormat;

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
