//! Background glow (UI-27): accent light behind the top of the content card, in one of a few
//! shapes. gpui has no custom shaders, so the light is painted once on the CPU into a texture
//! and the GPU only stretches it over the card; it is rebuilt when the theme, shape, strength
//! or texture size changes, never per frame. The dot grid's dots are drawn as quads instead,
//! so they stay crisp at any display scale.
//!
//! Every shape is laid out in texture widths (x 0..1, y 0..[`ASPECT`]), so it keeps its
//! composition when the card is larger or smaller (#181).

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

/// Height of the glow over its width: the whole card's width, and about this much of it
/// down (less on a wide, short card).
pub const ASPECT: f32 = 460.0 / 720.0;

/// Texture size for a glow shown `device_width` physical pixels wide. The light is soft, so
/// a texture about two thirds of the shown size looks the same and its dither still hides
/// 8-bit banding; it only grows in steps, so resizing a window rarely repaints it.
pub fn texture_size(device_width: f32) -> (u32, u32) {
    let w = if device_width <= 1500.0 {
        720
    } else if device_width <= 2600.0 {
        1080
    } else {
        1440
    };
    (w, (w as f32 * ASPECT).round() as u32)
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
    ///
    /// On a dark page the light is lighter than the page. On a light page a lighter colour
    /// would not show, so there it is a tint: deeper and more saturated than the page,
    /// strongest at the source and paler as it fades, set from the page's own lightness.
    pub fn of(theme: &Theme, strength: f32) -> Self {
        let (la, c, h) = rgb_to_oklch(theme.accent_pick);
        let share = (c / max_chroma(la, h).max(1e-4)).clamp(0.0, 1.0);
        let dark = theme.appearance.is_dark();
        // Light pages take the accent as a tint: at full chroma it fights a warm paper.
        let share = if dark { share } else { share * 0.7 };
        let tone = |l: f32, dh: f32| {
            let h = h + dh * share;
            srgb(hsla_to_rgb24(oklch(l, share * max_chroma(l, h), h)))
        };
        let (hot, deep) = if dark {
            (tone(0.78, 14.0), tone(0.44, -26.0))
        } else {
            let (lb, _, _) = rgb_to_oklch(theme.background);
            (tone(lb - 0.32, 12.0), tone(lb - 0.20, -14.0))
        };
        Self {
            hot,
            deep,
            // On a light page Soft must still show: the curve lifts the lower strengths.
            strength: if dark { strength } else { strength.sqrt() },
        }
    }
}

fn srgb(rgb: u32) -> [f32; 3] {
    [16, 8, 0].map(|s| ((rgb >> s) & 0xff) as f32 / 255.0)
}

/// The glow as straight-alpha RGBA rows, `width` x `width * ASPECT`. Alpha reaches zero at
/// the bottom and at the side edges the light does not come from, so the texture has no
/// visible border. The dot grid paints only its wash here; see [`grid_dot`].
pub fn paint(shape: GlowShape, style: &GlowStyle, width: u32) -> Vec<u8> {
    let w = width as usize;
    let h = (width as f32 * ASPECT).round() as usize;
    let mut out = vec![0u8; w * h * 4];
    let hot = style.hot.map(to_linear);
    let deep = style.deep.map(to_linear);
    let mut seed = 0x9e37_79b9_u32;
    for y in 0..h {
        let fy = (y as f32 + 0.5) / w as f32;
        for x in 0..w {
            let fx = (x as f32 + 0.5) / w as f32;
            let (a, t) = match shape {
                GlowShape::Leak => leak(fx, fy),
                GlowShape::Aurora => aurora(fx, fy),
                GlowShape::Lamp => lamp(fx, fy),
                GlowShape::DotGrid => (grid_light(fx, fy) * 0.25, grid_light(fx, fy)),
            };
            let a = cover(shape, a, fx, fy) * style.strength;
            let i = (y * w + x) * 4;
            for (c, byte) in mix(&deep, &hot, t).into_iter().enumerate() {
                out[i + c] = dither(byte, &mut seed);
            }
            out[i + 3] = dither(a, &mut seed);
        }
    }
    out
}

/// One dot of the dot grid: its opacity and sRGB colour at `(fx, fy)` in texture widths,
/// or `None` where it is too faint to draw.
pub fn grid_dot(style: &GlowStyle, fx: f32, fy: f32) -> Option<(f32, [f32; 3])> {
    let light = grid_light(fx, fy);
    let a = cover(GlowShape::DotGrid, light * 2.2, fx, fy) * style.strength;
    (a >= 1.0 / 255.0).then(|| {
        let rgb = mix(&style.deep.map(to_linear), &style.hot.map(to_linear), light);
        (a, rgb)
    })
}

/// Spacing of the dot grid's dots, in logical pixels.
pub const GRID_SPACING: f32 = 20.0;
/// Diameter of one dot, in logical pixels.
pub const GRID_DOT: f32 = 2.2;

/// `cover` faded out toward the texture's edges, then rolled off instead of clipped so a
/// source never turns into a flat disc.
fn cover(shape: GlowShape, a: f32, fx: f32, fy: f32) -> f32 {
    let sides = match shape {
        GlowShape::Leak => smoothstep(0.0, 0.3, fx),
        GlowShape::Lamp => smoothstep(0.0, 0.12, fx) * smoothstep(0.0, 0.12, 1.0 - fx),
        _ => smoothstep(0.0, 0.12, fx),
    };
    let a = a * sides * (1.0 - smoothstep(0.5, 1.0, fy / ASPECT));
    1.0 - (-a * 1.1).exp()
}

/// The deep tone moved `t` of the way to the hot one, in linear light, as sRGB 0..1.
fn mix(deep: &[f32; 3], hot: &[f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2].map(|c| to_srgb(deep[c] + (hot[c] - deep[c]) * t))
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

/// The dot grid's light: from the top-right corner.
fn grid_light(fx: f32, fy: f32) -> f32 {
    let (dx, dy) = (fx - 1.0, fy);
    (-(dx * dx + dy * dy).sqrt() / 0.36).exp()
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

    fn alpha(px: &[u8], w: u32, x: u32, y: u32) -> u8 {
        px[((y * w + x) * 4 + 3) as usize]
    }

    #[test]
    fn every_shape_fades_out_before_its_inner_edges() {
        for shape in SHAPES {
            let (w, h) = texture_size(1000.0);
            let px = paint(shape, &style(), w);
            assert_eq!(px.len(), (w * h * 4) as usize);
            for y in 0..h {
                assert!(alpha(&px, w, 0, y) <= 1, "{shape:?} left edge at {y}");
                if shape == GlowShape::Lamp {
                    assert!(alpha(&px, w, w - 1, y) <= 1, "{shape:?} right at {y}");
                }
            }
            for x in 0..w {
                assert!(alpha(&px, w, x, h - 1) <= 1, "{shape:?} bottom at {x}");
            }
        }
    }

    #[test]
    fn the_light_comes_from_where_each_shape_says() {
        let (w, h) = texture_size(1000.0);
        let leak = paint(GlowShape::Leak, &style(), w);
        let corner = alpha(&leak, w, w - 1, 0);
        assert!(corner > 100, "{corner}");
        assert!(alpha(&leak, w, w / 4, h * 3 / 4) < corner / 4);
        let lamp = paint(GlowShape::Lamp, &style(), w);
        let top = alpha(&lamp, w, w / 2, 0);
        assert!(top > 150, "{top}");
        assert!(alpha(&lamp, w, w / 8, 0) < top / 3);
        let near = grid_dot(&style(), 0.95, 0.02).expect("lit corner").0;
        let far = grid_dot(&style(), 0.2, 0.5).map_or(0.0, |d| d.0);
        assert!(near > far * 4.0, "{near} vs {far}");
    }

    #[test]
    fn the_composition_does_not_depend_on_the_texture_size() {
        for shape in SHAPES {
            let (small, _) = texture_size(1000.0);
            let (large, _) = texture_size(3000.0);
            let a = paint(shape, &style(), small);
            let b = paint(shape, &style(), large);
            // The same points, a fifth and three fifths across and a third down.
            for (fx, fy) in [(0.2, 0.33), (0.6, 0.33), (0.9, 0.1)] {
                let at = |px: &[u8], w: u32| {
                    let y = (fy * w as f32 * ASPECT) as u32;
                    alpha(px, w, (fx * w as f32) as u32, y)
                };
                let (pa, pb) = (at(&a, small), at(&b, large));
                assert!(pa.abs_diff(pb) <= 4, "{shape:?} at {fx},{fy}: {pa} vs {pb}");
            }
        }
    }

    /// How far apart two sRGB colours look (OKLab distance).
    fn delta(a: [f32; 3], b: [f32; 3]) -> f32 {
        let lab = |c: [f32; 3]| {
            let rgb = c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u32);
            let (l, ch, h) = rgb_to_oklch(rgb[0] << 16 | rgb[1] << 8 | rgb[2]);
            let h = h.to_radians();
            [l, ch * h.cos(), ch * h.sin()]
        };
        let (a, b) = (lab(a), lab(b));
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    }

    #[test]
    fn the_glow_shows_on_every_preset_light_or_dark() {
        use crate::theme::{Surface, ThemePreset};
        let themes = ThemePreset::ALL
            .map(|p| (p.name, p.theme(Surface::Opaque)))
            .into_iter()
            // A custom light page with an accent of another hue (sage and blue).
            .chain([("sage", Theme::new(0xe5ebd9, 0x0979ff, Surface::Opaque))]);
        for (name, theme) in themes {
            let bg = srgb(theme.background);
            for (strength, min) in [(1.0, 0.10), (0.6, 0.09)] {
                let glow = GlowStyle::of(&theme, strength);
                // The cover near the source after the roll-off, as `cover` gives it.
                let a = (1.0 - (-1.1_f32).exp()) * glow.strength;
                let peak = [0, 1, 2].map(|c| bg[c] + (glow.hot[c] - bg[c]) * a);
                let d = delta(peak, bg);
                assert!(d >= min, "{name} at {strength}: {d}");
            }
        }
    }

    #[test]
    fn texture_size_grows_in_steps() {
        assert_eq!(texture_size(1300.0), (720, 460));
        assert_eq!(texture_size(1301.0), texture_size(1499.0));
        assert_eq!(texture_size(2560.0).0, 1080);
        assert_eq!(texture_size(3840.0).0, 1440);
    }

    #[test]
    fn strength_scales_the_cover_and_is_deterministic() {
        let (w, _) = texture_size(1000.0);
        let full = paint(GlowShape::Leak, &style(), w);
        let half = paint(
            GlowShape::Leak,
            &GlowStyle {
                strength: 0.5,
                ..style()
            },
            w,
        );
        assert_eq!(full, paint(GlowShape::Leak, &style(), w));
        let (a, b) = (alpha(&full, w, w - 40, 40), alpha(&half, w, w - 40, 40));
        assert!(b.abs_diff(a / 2) <= 2, "{a} vs {b}");
    }
}
