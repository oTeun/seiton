//! Background glow (UI-27): accent light behind the top of the content card, in one of a few
//! shapes. gpui has no custom shaders, so the light is painted once on the CPU into a texture
//! and the GPU only stretches it; it is rebuilt when the theme, shape or strength changes,
//! never per frame.

use crate::theme::{Theme, hsla_to_rgb24, max_chroma, oklch, rgb_to_oklch};

/// What the light looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlowShape {
    /// One soft beam falling in from the top-right corner.
    Leak,
    /// Soft clouds of colour drifting along the top.
    Aurora,
    /// A bright line on the top edge with a cone of light under it.
    Lamp,
    /// A fine dot grid lit from the top-right corner.
    DotGrid,
}

impl GlowShape {
    /// Texture size, and how much it is stretched on screen. Soft shapes are painted small:
    /// the upscale softens them and the dither stays fine enough to hide 8-bit banding. The
    /// dots are painted at full size so they stay crisp.
    pub fn texture(self) -> (u32, u32, f32) {
        match self {
            GlowShape::DotGrid => (1080, 690, 1.0),
            _ => (720, 460, 1.5),
        }
    }

    /// Centred on the card's top edge; the others sit in its top-right corner.
    pub fn centred(self) -> bool {
        self == GlowShape::Lamp
    }
}

/// The colours and cover of the glow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlowStyle {
    /// Accent near the light source, sRGB 0..1.
    pub hot: [f32; 3],
    /// Accent where the light fades into the page, sRGB 0..1.
    pub deep: [f32; 3],
    /// Peak opacity over the page.
    pub strength: f32,
}

impl GlowStyle {
    /// The glow in `theme`'s accent at `strength` (0..1). It warms a little toward the
    /// source and cools into the page, like light through haze; a grey accent stays grey.
    pub fn of(theme: &Theme, strength: f32) -> Self {
        let (la, c, h) = rgb_to_oklch(theme.accent_pick);
        let share = (c / max_chroma(la, h).max(1e-4)).clamp(0.0, 1.0);
        let tone = |l: f32, dh: f32| {
            let h = h + dh * share;
            srgb(hsla_to_rgb24(oklch(l, share * max_chroma(l, h), h)))
        };
        let dark = theme.appearance.is_dark();
        let (hot, deep) = if dark {
            (tone(0.78, 14.0), tone(0.44, -26.0))
        } else {
            (tone(0.86, 12.0), tone(0.74, -14.0))
        };
        Self {
            hot,
            deep,
            // Light pages show a tint far sooner than dark ones.
            strength: if dark { strength } else { strength * 0.55 },
        }
    }
}

fn srgb(rgb: u32) -> [f32; 3] {
    [16, 8, 0].map(|s| ((rgb >> s) & 0xff) as f32 / 255.0)
}

/// The glow as straight-alpha RGBA rows at [`GlowShape::texture`]'s size. Alpha reaches
/// zero at the bottom edge and at every side edge inside the card, so the texture has no
/// visible border.
pub fn paint(shape: GlowShape, style: &GlowStyle) -> Vec<u8> {
    let (w, h, _) = shape.texture();
    let (w, h) = (w as usize, h as usize);
    let mut out = vec![0u8; w * h * 4];
    // Coordinates in texture widths, y down.
    let aspect = h as f32 / w as f32;
    let hot = style.hot.map(to_linear);
    let deep = style.deep.map(to_linear);
    let mut seed = 0x9e37_79b9_u32;
    for y in 0..h {
        let fy = (y as f32 + 0.5) / w as f32;
        let ny = fy / aspect;
        for x in 0..w {
            let fx = (x as f32 + 0.5) / w as f32;
            let (a, t) = match shape {
                GlowShape::Leak => leak(fx, fy),
                GlowShape::Aurora => aurora(fx, fy),
                GlowShape::Lamp => lamp(fx, fy),
                GlowShape::DotGrid => dot_grid(x, y, fx, fy),
            };
            let sides = match shape {
                GlowShape::Leak => smoothstep(0.0, 0.3, fx),
                GlowShape::Lamp => smoothstep(0.0, 0.12, fx) * smoothstep(0.0, 0.12, 1.0 - fx),
                _ => smoothstep(0.0, 0.12, fx),
            };
            let a = a * sides * (1.0 - smoothstep(0.5, 1.0, ny));
            // Roll off instead of clipping, so a source never turns into a flat disc.
            let a = (1.0 - (-a * 1.1).exp()) * style.strength;
            let t = t.clamp(0.0, 1.0);
            let i = (y * w + x) * 4;
            for c in 0..3 {
                let lin = deep[c] + (hot[c] - deep[c]) * t;
                out[i + c] = dither(to_srgb(lin), &mut seed);
            }
            out[i + 3] = dither(a, &mut seed);
        }
    }
    out
}

// Each shape gives (cover, heat) for a point: how much light, and how far from the deep
// tone toward the hot one it is.

/// A beam from just past the top-right corner, down and to the left, flatter than the
/// diagonal so it runs along the page header; it widens as it travels.
fn leak(fx: f32, fy: f32) -> (f32, f32) {
    let (dx, dy) = (fx - 1.06, fy + 0.10);
    let (ax, ay) = (-0.83_f32, 0.56_f32);
    let d = (dx * dx + dy * dy).sqrt();
    let along = dx * ax + dy * ay;
    let off = dx * ay - dy * ax;
    let width = 0.06 + 0.22 * along.max(0.0);
    let bloom = (-(d / 0.20).powi(2)).exp();
    let beam = (-(off / width).powi(2)).exp() * (-along.max(0.0) / 0.62).exp();
    let wash = (-d / 0.42).exp();
    let a = bloom * 0.45 + beam * 0.85 + wash * 0.20;
    (a, (bloom + beam * 0.55).min(1.0).powf(1.4))
}

fn blob(fx: f32, fy: f32, cx: f32, cy: f32, rx: f32, ry: f32) -> f32 {
    (-(((fx - cx) / rx).powi(2) + ((fy - cy) / ry).powi(2))).exp()
}

/// Three clouds along the top, hot on the right, deep on the left.
fn aurora(fx: f32, fy: f32) -> (f32, f32) {
    let b1 = blob(fx, fy, 0.82, -0.02, 0.26, 0.17);
    let b2 = blob(fx, fy, 0.42, -0.06, 0.30, 0.15);
    let b3 = blob(fx, fy, 1.02, 0.22, 0.16, 0.20);
    let a = b1 * 0.50 + b2 * 0.32 + b3 * 0.30;
    (a, (b1 * 0.9 + b3 * 0.5) / (b1 + b2 + b3 + 1e-3))
}

/// A line along the top edge, brightest in the middle, and a widening cone under it.
fn lamp(fx: f32, fy: f32) -> (f32, f32) {
    let dx = fx - 0.5;
    let line = (-(dx / 0.22).powi(2)).exp() * (-(fy / 0.004).powi(2)).exp();
    let cone = (-(dx / (0.16 + fy * 0.8)).powi(2)).exp() * (-fy / 0.22).exp();
    (line * 2.0 + cone, (line * 2.0 + cone * 0.45).min(1.0))
}

/// Dots every 20 px, lit from the top-right corner, over a faint wash.
fn dot_grid(x: usize, y: usize, fx: f32, fy: f32) -> (f32, f32) {
    let (gx, gy) = ((x % 20) as f32 - 10.0, (y % 20) as f32 - 10.0);
    let dot = 1.0 - smoothstep(0.6, 1.6, (gx * gx + gy * gy).sqrt());
    let (dx, dy) = (fx - 1.0, fy);
    let light = (-(dx * dx + dy * dy).sqrt() / 0.36).exp();
    (dot * light * 2.2 + light * 0.25, light)
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 0..1 to a byte with +-1 LSB triangular noise, so the dark gradient does not band.
fn dither(v: f32, seed: &mut u32) -> u8 {
    let mut next = || {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 17;
        *seed ^= *seed << 5;
        (*seed & 0xffff) as f32 / 65535.0
    };
    let n = next() - next();
    (v * 255.0 + n).round().clamp(0.0, 255.0) as u8
}

fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHAPES: [GlowShape; 4] = [
        GlowShape::Leak,
        GlowShape::Aurora,
        GlowShape::Lamp,
        GlowShape::DotGrid,
    ];

    fn style() -> GlowStyle {
        GlowStyle {
            hot: [0.9, 0.6, 0.2],
            deep: [0.5, 0.1, 0.05],
            strength: 1.0,
        }
    }

    fn alpha(shape: GlowShape, px: &[u8], x: u32, y: u32) -> u8 {
        let (w, _, _) = shape.texture();
        px[((y * w + x) * 4 + 3) as usize]
    }

    #[test]
    fn every_shape_fades_out_before_its_inner_edges() {
        for shape in SHAPES {
            let (w, h, _) = shape.texture();
            let px = paint(shape, &style());
            assert_eq!(px.len(), (w * h * 4) as usize);
            for y in 0..h {
                assert!(alpha(shape, &px, 0, y) <= 1, "{shape:?} left edge at {y}");
                if shape.centred() {
                    assert!(alpha(shape, &px, w - 1, y) <= 1, "{shape:?} right at {y}");
                }
            }
            for x in 0..w {
                assert!(alpha(shape, &px, x, h - 1) <= 1, "{shape:?} bottom at {x}");
            }
        }
    }

    #[test]
    fn the_light_comes_from_where_each_shape_says() {
        let (w, h, _) = GlowShape::Leak.texture();
        let leak = paint(GlowShape::Leak, &style());
        let corner = alpha(GlowShape::Leak, &leak, w - 1, 0);
        assert!(corner > 100, "{corner}");
        assert!(alpha(GlowShape::Leak, &leak, w / 4, h * 3 / 4) < corner / 4);
        let lamp = paint(GlowShape::Lamp, &style());
        let top = alpha(GlowShape::Lamp, &lamp, w / 2, 0);
        assert!(top > 150, "{top}");
        assert!(alpha(GlowShape::Lamp, &lamp, w / 8, 0) < top / 3);
    }

    #[test]
    fn strength_scales_the_cover_and_is_deterministic() {
        let full = paint(GlowShape::Leak, &style());
        let half = paint(
            GlowShape::Leak,
            &GlowStyle {
                strength: 0.5,
                ..style()
            },
        );
        assert_eq!(full, paint(GlowShape::Leak, &style()));
        let (w, _, _) = GlowShape::Leak.texture();
        let (a, b) = (
            alpha(GlowShape::Leak, &full, w - 40, 40),
            alpha(GlowShape::Leak, &half, w - 40, 40),
        );
        assert!(b.abs_diff(a / 2) <= 2, "{a} vs {b}");
    }
}
