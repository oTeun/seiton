//! Contrast solving for free-form themes: whatever accent, tint, depth or transparency a
//! user picks, text and accent tones are nudged along oklch lightness until they keep
//! their contrast targets on every plane they are painted on.

use gpui::{Hsla, Rgba};

use super::{Lch, contrast, oklch, oklch_to_linear};

/// Lightness step of the search; fine enough that a solved tone lands within 0.01 of the
/// least change that passes.
const STEP: f32 = 0.0025;

/// The most chroma hue `h` can carry at lightness `l` inside the sRGB gamut.
pub(super) fn max_chroma(l: f32, h: f32) -> f32 {
    let inside = |c: f32| {
        oklch_to_linear(l, c, h)
            .iter()
            .all(|v| (-1e-4..=1.0 + 1e-4).contains(v))
    };
    let (mut lo, mut hi) = (0.0_f32, 0.4_f32);
    if inside(hi) {
        return hi;
    }
    for _ in 0..24 {
        let mid = (lo + hi) / 2.0;
        if inside(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// `(l, c, h)` with the chroma cut back into the gamut.
pub(super) fn fit((l, c, h): Lch) -> Lch {
    (l, c.min(max_chroma(l, h)), h)
}

/// Paint an in-gamut [`Lch`].
pub(super) fn paint(lch: Lch) -> Hsla {
    let (l, c, h) = fit(lch);
    oklch(l, c, h)
}

/// A contrast requirement: at least `min` against each colour in `on`.
pub(super) struct Target<'a> {
    pub on: &'a [Hsla],
    pub min: f32,
}

fn meets(color: Hsla, targets: &[Target]) -> bool {
    targets
        .iter()
        .all(|t| t.on.iter().all(|&p| contrast(color, p) >= t.min))
}

/// Move `lch` along lightness (`lighter` up, else down) until it meets every target,
/// keeping hue and as much chroma as the gamut allows. Returns the tone unchanged when it
/// already passes, and the end of the scale when nothing does.
pub(super) fn solve(lch: Lch, lighter: bool, targets: &[Target]) -> Lch {
    let (mut l, c, h) = lch;
    loop {
        let tone = fit((l, c, h));
        if meets(paint(tone), targets) {
            return tone;
        }
        let next = if lighter { l + STEP } else { l - STEP };
        if !(0.0..=1.0).contains(&next) {
            return tone;
        }
        l = next;
    }
}

/// `top` painted over the opaque `under`, sRGB blending like the renderer.
pub(super) fn over(top: Hsla, under: Hsla) -> Hsla {
    let (t, u) = (Rgba::from(top), Rgba::from(under));
    let mix = |a: f32, b: f32| a * top.a + b * (1.0 - top.a);
    Rgba {
        r: mix(t.r, u.r),
        g: mix(t.g, u.g),
        b: mix(t.b, u.b),
        a: 1.0,
    }
    .into()
}

/// Relative luminance order key (contrast against black).
pub(super) fn luminance(c: Hsla) -> f32 {
    contrast(c, gpui::hsla(0.0, 0.0, 0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn max_chroma_is_the_gamut_edge() {
        for h in [0.0, 60.0, 140.0, 200.0, 280.0] {
            let c = max_chroma(0.6, h);
            assert!(c > 0.05, "{h} {c}");
            let rgb = oklch_to_linear(0.6, c * 1.05, h);
            assert!(rgb.iter().any(|v| !(0.0..=1.0).contains(v)), "{h} edge");
        }
        assert!(paint((0.0, 0.2, 30.0)).l < 0.01, "black stays black");
    }

    #[test]
    fn solve_finds_the_nearest_passing_tone() {
        let white = gpui::hsla(0.0, 0.0, 1.0, 1.0);
        let on = [white];
        let targets = [Target { on: &on, min: 4.5 }];
        let start = (0.9, 0.1, 250.0);
        let (l, _, h) = solve(start, false, &targets);
        assert_eq!(h, 250.0);
        assert!(contrast(paint((l, 0.1, h)), white) >= 4.5);
        assert!(contrast(paint((l + 0.01, 0.1, h)), white) < 4.5, "nearest");
        // A tone that passes is left alone.
        assert_eq!(solve((0.3, 0.05, 250.0), false, &targets).0, 0.3);
    }
}
