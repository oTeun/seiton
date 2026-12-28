//! Background glow (UI-27): accent light behind the top of the content card, in one of a few
//! shapes. gpui has no custom shaders, so the light is painted once on the CPU into a texture
//! and the GPU only stretches it over the card; it is rebuilt when the theme, shape, strength
//! or texture size changes, never per frame. The dot grid's dots are drawn as quads instead,
//! so they stay crisp at any display scale.
//!
//! Every shape is laid out in texture widths (x 0..1, y 0..[`ASPECT`]), so it keeps its
//! composition when the card is larger or smaller (#181).

mod stars;
mod studies;

pub use studies::AURORA_VARIANTS;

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
    /// A wave of light passing across a fixed grid.
    DotGrid,
    /// A band of stardust with points of light and meteor trails.
    Stars,
}

impl GlowShape {
    /// Named variations for this shape; empty for single-style shapes (variations can be
    /// added to any shape later without changing the settings schema).
    pub fn variants(self) -> &'static [&'static str] {
        match self {
            Self::Aurora => &AURORA_VARIANTS,
            Self::Leak | Self::Lamp | Self::DotGrid | Self::Stars => &[],
        }
    }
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
    /// The selected shape's adjustment, from 0 to 100.
    pub tuning: u8,
    /// Selected variation index for shapes with multiple styles (0 for single-style shapes).
    pub variant: u8,
    /// High-contrast pinpoint accents, darker on light backgrounds.
    pub glint: [f32; 3],
    /// Whether the page behind the glow is dark.
    pub dark: bool,
    /// OKLCH hue (degrees) of the user's accent colour.
    pub accent_hue: f32,
    /// Accent chroma share (0..1); 0 keeps multi-layer backdrops achromatic for grey accents.
    pub accent_share: f32,
    /// OKLCH lightness of the page background (used to derive legible tints on light themes).
    pub bg_lightness: f32,
}

impl GlowStyle {
    /// The glow in `theme`'s accent at `strength` (0..1). It warms a little toward the
    /// source and cools into the page, like light through haze; a grey accent stays grey.
    ///
    /// On a dark page the light is lighter than the page. On a light page a lighter colour
    /// would not show, so there it is a tint: deeper and more saturated than the page,
    /// strongest at the source and paler as it fades, set from the page's own lightness.
    pub fn of(theme: &Theme, strength: f32) -> Self {
        Self::from_palette(
            theme.background,
            theme.accent_pick,
            theme.appearance.is_dark(),
            strength,
        )
    }

    /// Like [`Self::of`], from raw palette inputs so background threads can build styles
    /// without holding a [`Theme`] and the UI thread can key caches without running OKLCH math.
    pub fn from_palette(background: u32, accent_pick: u32, dark: bool, strength: f32) -> Self {
        let (la, c, h) = rgb_to_oklch(accent_pick);
        let share = (c / max_chroma(la, h).max(1e-4)).clamp(0.0, 1.0);
        let (lb, _, _) = rgb_to_oklch(background);
        // Light pages take the accent as a tint: at full chroma it fights a warm paper.
        let share = if dark { share } else { share * 0.7 };
        let tone = |l: f32, dh: f32| {
            let h = h + dh * share;
            srgb(hsla_to_rgb24(oklch(l, share * max_chroma(l, h), h)))
        };
        let (hot, deep) = if dark {
            (tone(0.78, 14.0), tone(0.44, -26.0))
        } else {
            (tone(lb - 0.32, 12.0), tone(lb - 0.20, -14.0))
        };
        Self {
            hot,
            deep,
            tuning: 50,
            variant: 0,
            glint: tone(if dark { 0.94 } else { 0.40 }, 4.0),
            dark,
            accent_hue: h,
            accent_share: share,
            bg_lightness: lb,
            // On a light page Soft must still show: the curve lifts the lower strengths.
            strength: if dark { strength } else { strength.sqrt() },
        }
    }

    /// Derive a pigment tone from this style's accent via OKLCH hue shift `dh` (degrees),
    /// dark-mode lightness `dark_l` (0..1), and chroma multiplier `chroma` (0..1).
    pub(crate) fn tone(&self, dark_l: f32, dh: f32, chroma: f32) -> [f32; 3] {
        let h = self.accent_hue + dh * self.accent_share;
        let l = if self.dark {
            dark_l
        } else {
            // Map brighter dark-mode highlights to richer, deeper watercolour tints over light
            // paper so every Aurora layer stays visible and balanced.
            let t = ((dark_l - 0.42) / 0.53).clamp(0.0, 1.0);
            (self.bg_lightness - 0.14 - t * 0.28).clamp(0.30, (self.bg_lightness - 0.12).max(0.30))
        };
        let share = (self.accent_share * chroma).clamp(0.0, 1.0);
        srgb(hsla_to_rgb24(oklch(l, share * max_chroma(l, h), h)))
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
    let amount = f32::from(style.tuning) * 0.01;
    let aurora_pal =
        (shape == GlowShape::Aurora).then(|| studies::AuroraPalette::of(style.variant, style));
    let mut seed = 0x9e37_79b9_u32;
    for y in 0..h {
        let fy = (y as f32 + 0.5) / w as f32;
        for x in 0..w {
            let fx = (x as f32 + 0.5) / w as f32;
            let (a, rgb) = match shape {
                GlowShape::Aurora => studies::aurora(
                    style.variant,
                    aurora_pal.as_ref().expect("aurora palette"),
                    fx,
                    fy,
                    amount,
                ),
                _ => {
                    let (a, t) = match shape {
                        GlowShape::Leak => leak(fx, fy, amount),
                        GlowShape::Lamp => lamp(fx, fy, amount),
                        GlowShape::DotGrid => {
                            let light = grid_light(fx, fy);
                            (light * 0.32, light * 0.5)
                        }
                        GlowShape::Stars => stars::haze(fx, fy),
                        GlowShape::Aurora => unreachable!(),
                    };
                    (a, mix(&deep, &hot, t))
                }
            };
            if a <= 1e-4 {
                continue;
            }
            let a = cover(shape, a, fx, fy) * style.strength;
            if a <= 1e-4 {
                continue;
            }
            let i = (y * w + x) * 4;
            for (c, byte) in rgb.into_iter().enumerate() {
                out[i + c] = dither(byte, &mut seed);
            }
            out[i + 3] = dither(a, &mut seed);
        }
    }
    if shape == GlowShape::Stars {
        stars::scatter(&mut out, w, style);
    }
    out
}

/// Representative colours sampled from a rendered top glow texture, used to drive the
/// lower-canvas bounce wash, mode echo, and sidebar bleed without duplicating palettes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AmbientPalette {
    /// Brightest signature hue of the backdrop (sRGB 0..1).
    pub primary: [f32; 3],
    /// Contrasting secondary hue of the backdrop (sRGB 0..1).
    pub secondary: [f32; 3],
    /// Deeper shadow/atmosphere tone (sRGB 0..1).
    pub deep: [f32; 3],
    /// Colour near the left edge of the content card, for the sidebar bleed (sRGB 0..1).
    pub side: [f32; 3],
}

/// Derive an [`AmbientPalette`] directly from a rendered top glow texture (`paint` output),
/// so every current and future backdrop or variation automatically gets matching full-window
/// atmosphere with zero hardcoded colour tables.
pub fn sample_ambient(rgba: &[u8], width: u32, height: u32, style: &GlowStyle) -> AmbientPalette {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return AmbientPalette {
            primary: style.hot,
            secondary: style.deep,
            deep: style.deep,
            side: style.hot,
        };
    }

    let mut peak = 0.0_f32;
    let mut sum_all = [0.0_f32; 3];
    let mut w_all = 0.0_f32;
    let mut sum_left = [0.0_f32; 3];
    let mut w_left = 0.0_f32;

    let step = (w / 96).max(1);
    for y in (0..h).step_by(step) {
        for x in (0..w).step_by(step) {
            let i = (y * w + x) * 4;
            let a = f32::from(rgba[i + 3]) / 255.0;
            if a <= 0.01 {
                continue;
            }
            peak = peak.max(a);
            let rgb = [0, 1, 2].map(|c| f32::from(rgba[i + c]) / 255.0);
            for c in 0..3 {
                sum_all[c] += rgb[c] * a;
            }
            w_all += a;
            if x < w / 3 {
                for c in 0..3 {
                    sum_left[c] += rgb[c] * a;
                }
                w_left += a;
            }
        }
    }

    if w_all <= 1e-4 {
        return AmbientPalette {
            primary: style.hot,
            secondary: style.deep,
            deep: style.deep,
            side: style.hot,
        };
    }
    let avg_all = sum_all.map(|v| v / w_all);

    let mut sum_pri = [0.0_f32; 3];
    let mut w_pri = 0.0_f32;
    let mut sum_deep = [0.0_f32; 3];
    let mut w_deep = 0.0_f32;
    let hi_cut = peak * 0.52;
    let lo_cut = peak * 0.14;

    for y in (0..h).step_by(step) {
        for x in (0..w).step_by(step) {
            let i = (y * w + x) * 4;
            let a = f32::from(rgba[i + 3]) / 255.0;
            if a <= lo_cut {
                continue;
            }
            let rgb = [0, 1, 2].map(|c| f32::from(rgba[i + c]) / 255.0);
            if a >= hi_cut {
                let wt = a * a;
                for c in 0..3 {
                    sum_pri[c] += rgb[c] * wt;
                }
                w_pri += wt;
            } else {
                for c in 0..3 {
                    sum_deep[c] += rgb[c] * a;
                }
                w_deep += a;
            }
        }
    }

    let primary = if w_pri > 1e-4 {
        sum_pri.map(|v| v / w_pri)
    } else {
        avg_all
    };
    let deep = if w_deep > 1e-4 {
        sum_deep.map(|v| v / w_deep)
    } else {
        style.deep
    };

    // Secondary: weighted toward pixels that contrast most with `primary`.
    let mut sum_sec = [0.0_f32; 3];
    let mut w_sec = 0.0_f32;
    for y in (0..h).step_by(step) {
        for x in (0..w).step_by(step) {
            let i = (y * w + x) * 4;
            let a = f32::from(rgba[i + 3]) / 255.0;
            if a <= lo_cut {
                continue;
            }
            let rgb = [0, 1, 2].map(|c| f32::from(rgba[i + c]) / 255.0);
            let dist = ((rgb[0] - primary[0]).powi(2)
                + (rgb[1] - primary[1]).powi(2)
                + (rgb[2] - primary[2]).powi(2))
            .sqrt();
            let wt = a * dist * dist;
            for c in 0..3 {
                sum_sec[c] += rgb[c] * wt;
            }
            w_sec += wt;
        }
    }
    let secondary = if w_sec > 1e-3 {
        sum_sec.map(|v| v / w_sec)
    } else {
        deep
    };

    // Blend left-edge colour with overall primary so corner-right beams still tint the sidebar.
    let side = if w_left > w_all * 0.08 {
        let left = sum_left.map(|v| v / w_left);
        [0, 1, 2].map(|c| left[c] * 0.65 + primary[c] * 0.35)
    } else {
        [0, 1, 2].map(|c| avg_all[c] * 0.55 + primary[c] * 0.45)
    };

    AmbientPalette {
        primary,
        secondary,
        deep,
        side,
    }
}

/// Full-card lower ambient bounce wash and mode-specific echo (straight-alpha RGBA, `width` x
/// `height`). Fades to zero across the upper third so it complements the top glow without
/// muddying it.
pub fn paint_ambient(
    shape: GlowShape,
    style: &GlowStyle,
    palette: &AmbientPalette,
    width: u32,
    height: u32,
) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut out = vec![0u8; w * h * 4];
    let pri = palette.primary.map(to_linear);
    let sec = palette.secondary.map(to_linear);
    let deep = palette.deep.map(to_linear);
    let scale = style.strength * if style.dark { 1.0 } else { 0.72 };
    let mut seed = 0x517c_c1b7_u32;

    for y in 0..h {
        let fy = (y as f32 + 0.5) / h as f32;
        // Stay completely clear of the top edge so the primary top glow stays crisp.
        let lower_fade = smoothstep(0.28, 0.72, fy);
        if lower_fade <= 0.0 {
            continue;
        }
        for x in 0..w {
            let fx = (x as f32 + 0.5) / w as f32;

            // Opposite-corner bounce wash (bottom-left secondary + bottom-right primary).
            let bl = blob(fx, fy, 0.14, 0.96, 0.42, 0.36);
            let br = blob(fx, fy, 0.92, 0.92, 0.38, 0.32);

            let mut w_pri = br * 0.13;
            let mut w_sec = bl * 0.19;
            let mut w_deep = (bl + br) * 0.06;

            // Mode-specific lower echo.
            match shape {
                GlowShape::Stars => {
                    let neb = blob(fx, fy, 0.58, 0.96, 0.55, 0.24);
                    w_deep += neb * 0.14;
                    w_sec += neb * 0.06;
                }
                GlowShape::Aurora => {
                    let refl_l = blob(fx, fy, 0.38, 0.98, 0.46, 0.16);
                    let refl_r = blob(fx, fy, 0.76, 0.96, 0.44, 0.18);
                    w_pri += refl_l * 0.16;
                    w_sec += refl_r * 0.15;
                    w_deep += smoothstep(0.68, 1.0, fy) * 0.10;
                }
                GlowShape::Leak | GlowShape::Lamp | GlowShape::DotGrid => {}
            }

            let total = (w_pri + w_sec + w_deep) * lower_fade;
            if total <= 1e-4 {
                continue;
            }
            let inv = 1.0 / (w_pri + w_sec + w_deep).max(1e-6);
            let rgb = [0, 1, 2]
                .map(|c| to_srgb((pri[c] * w_pri + sec[c] * w_sec + deep[c] * w_deep) * inv));
            let a = (1.0 - (-total * 1.1).exp()) * scale;
            let i = (y * w + x) * 4;
            for (c, byte) in rgb.into_iter().enumerate() {
                out[i + c] = dither(byte, &mut seed);
            }
            out[i + 3] = dither(a, &mut seed);
        }
    }

    out
}

/// Subtle bleed layer painted behind the left sidebar so the backdrop does not stop at a hard
/// vertical line against the content card.
pub fn paint_sidebar_bleed(
    style: &GlowStyle,
    palette: &AmbientPalette,
    width: u32,
    height: u32,
) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut out = vec![0u8; w * h * 4];
    let side = palette.side.map(to_linear);
    let sec = palette.secondary.map(to_linear);
    let deep = palette.deep.map(to_linear);
    let scale = style.strength * if style.dark { 1.0 } else { 0.65 };
    let mut seed = 0x7f4a_7c15_u32;

    for y in 0..h {
        let fy = (y as f32 + 0.5) / h as f32;
        for x in 0..w {
            let fx = (x as f32 + 0.5) / w as f32;
            // Bleed in from the right border (adjacent to the content card) near the top, plus
            // a whisper of secondary light near the bottom-right.
            // Zero behind the titlebar (top ~5 %), so it never ends in a seam under the launcher.
            let top = blob(fx, fy, 1.04, 0.12, 0.95, 0.30) * smoothstep(0.045, 0.14, fy);
            let low = blob(fx, fy, 1.04, 0.90, 0.85, 0.26);
            let w_side = top * 0.22;
            let w_deep = top * 0.08;
            let w_sec = low * 0.10;
            let total = w_side + w_deep + w_sec;
            if total <= 1e-4 {
                continue;
            }
            let inv = 1.0 / total;
            let rgb = [0, 1, 2]
                .map(|c| to_srgb((side[c] * w_side + deep[c] * w_deep + sec[c] * w_sec) * inv));
            let a = (1.0 - (-total * 1.1).exp()) * scale;
            let i = (y * w + x) * 4;
            for (c, byte) in rgb.into_iter().enumerate() {
                out[i + c] = dither(byte, &mut seed);
            }
            out[i + 3] = dither(a, &mut seed);
        }
    }
    out
}

/// An RGBA texture with one texel more on every side, which repeats the texel next to it.
pub fn repeat_border(px: &[u8], width: u32, height: u32) -> (Vec<u8>, u32, u32) {
    let (w, h) = (width as usize, height as usize);
    let mut out = Vec::with_capacity((w + 2) * (h + 2) * 4);
    for y in 0..h + 2 {
        let row = &px[y.saturating_sub(1).min(h - 1) * w * 4..][..w * 4];
        out.extend_from_slice(&row[..4]);
        out.extend_from_slice(row);
        out.extend_from_slice(&row[(w - 1) * 4..]);
    }
    (out, width + 2, height + 2)
}

/// Dot size and opacity follow the wave. Density changes the spacing, never the phase.
pub fn grid_dot(style: &GlowStyle, fx: f32, fy: f32) -> Option<(f32, [f32; 3], f32)> {
    let hot = style.hot.map(to_linear);
    let glint = style.glint.map(to_linear);
    grid_dot_linear(style, &hot, &glint, fx, fy)
}

fn grid_dot_linear(
    style: &GlowStyle,
    hot: &[f32; 3],
    glint: &[f32; 3],
    fx: f32,
    fy: f32,
) -> Option<(f32, [f32; 3], f32)> {
    let light = grid_light(fx, fy);
    let a = cover(GlowShape::DotGrid, light * 1.7, fx, fy) * style.strength;
    (a >= 1.0 / 255.0).then(|| (a, mix(hot, glint, light), 1.35 + light * 2.2))
}

/// Rasterize the complete [`GlowShape::DotGrid`] layer (background wash + crisp anti-aliased
/// dots) into one straight-alpha RGBA texture at device pixel resolution, so painting costs a
/// single textured quad per frame instead of thousands of individual circle quads.
pub fn paint_dot_grid(
    style: &GlowStyle,
    logical_w: f32,
    logical_h: f32,
    device_scale: f32,
    preview: bool,
) -> (Vec<u8>, u32, u32) {
    let px_scale = device_scale.clamp(1.0, 2.0);
    let w = (logical_w * px_scale).round().max(1.0) as u32;
    let h = (logical_h * px_scale).round().max(1.0) as u32;
    let (wu, hu) = (w as usize, h as usize);
    let mut out = vec![0u8; wu * hu * 4];

    let hot = style.hot.map(to_linear);
    let deep = style.deep.map(to_linear);
    let glint = style.glint.map(to_linear);
    let mut seed = 0x9e37_79b9_u32;

    for y in 0..hu {
        let fy = (y as f32 + 0.5) / hu as f32 * ASPECT;
        for x in 0..wu {
            let fx = (x as f32 + 0.5) / wu as f32;
            let light = grid_light(fx, fy);
            let a = cover(GlowShape::DotGrid, light * 0.32, fx, fy) * style.strength;
            if a <= 1e-4 {
                continue;
            }
            let rgb = mix(&deep, &hot, light * 0.5);
            let i = (y * wu + x) * 4;
            for (c, byte) in rgb.into_iter().enumerate() {
                out[i + c] = dither(byte, &mut seed);
            }
            out[i + 3] = dither(a, &mut seed);
        }
    }

    let dot_scale = if preview { 0.38 } else { 1.0 };
    let spacing = grid_spacing(style) * dot_scale;
    let (cols, rows) = (
        (logical_w / spacing) as usize,
        (logical_h / spacing) as usize,
    );
    for row in 0..rows {
        let ly = (row as f32 + 0.5) * spacing;
        let fy = ly / logical_h * ASPECT;
        let cy = ly * px_scale;
        for col in 0..cols {
            let lx = (col as f32 + 0.5) * spacing;
            let fx = lx / logical_w;
            let Some((alpha, rgb, diameter)) = grid_dot_linear(style, &hot, &glint, fx, fy) else {
                continue;
            };
            let cx = lx * px_scale;
            let r = diameter * dot_scale * 0.5 * px_scale;
            let x0 = ((cx - r - 1.0).floor().max(0.0) as usize).min(wu);
            let x1 = ((cx + r + 1.0).ceil().max(0.0) as usize).min(wu);
            let y0 = ((cy - r - 1.0).floor().max(0.0) as usize).min(hu);
            let y1 = ((cy + r + 1.0).ceil().max(0.0) as usize).min(hu);
            for py in y0..y1 {
                let dy = py as f32 + 0.5 - cy;
                for px in x0..x1 {
                    let dx = px as f32 + 0.5 - cx;
                    let dist = dx.hypot(dy);
                    let cov = (r + 0.5 - dist).clamp(0.0, 1.0);
                    if cov <= 0.0 {
                        continue;
                    }
                    let sa = (alpha * cov).clamp(0.0, 1.0);
                    let idx = (py * wu + px) * 4;
                    let da = out[idx + 3] as f32 / 255.0;
                    let out_a = sa + da * (1.0 - sa);
                    if out_a > 1e-5 {
                        let inv = 1.0 / out_a;
                        for c in 0..3 {
                            let dc = out[idx + c] as f32 / 255.0;
                            let v = (rgb[c] * sa + dc * da * (1.0 - sa)) * inv;
                            out[idx + c] = (v * 255.0).round().clamp(0.0, 255.0) as u8;
                        }
                        out[idx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }

    (out, w, h)
}

/// Logical pixels. Even at full density leave room between the brightest dots.
pub fn grid_spacing(style: &GlowStyle) -> f32 {
    23.0 - 0.12 * f32::from(style.tuning)
}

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
fn leak(fx: f32, fy: f32, amount: f32) -> (f32, f32) {
    let (dx, dy) = (fx - 1.06, fy + 0.10);
    let (ax, ay) = (-0.83_f32, 0.56_f32);
    let d = (dx * dx + dy * dy).sqrt();
    let along = dx * ax + dy * ay;
    let off = dx * ay - dy * ax;
    let width = (0.06 + 0.22 * along.max(0.0)) * (0.5 + amount);
    let bloom = (-(d / 0.20).powi(2)).exp();
    let beam = (-(off / width).powi(2)).exp() * (-along.max(0.0) / 0.62).exp();
    let wash = (-d / 0.42).exp();
    let a = bloom * 0.45 + beam * 0.85 + wash * 0.20;
    (a, (bloom + beam * 0.55).min(1.0).powf(1.4))
}

fn blob(fx: f32, fy: f32, cx: f32, cy: f32, rx: f32, ry: f32) -> f32 {
    (-(((fx - cx) / rx).powi(2) + ((fy - cy) / ry).powi(2))).exp()
}

/// A line along the top edge, brightest in the middle, and a widening cone under it.
fn lamp(fx: f32, fy: f32, amount: f32) -> (f32, f32) {
    let dx = (fx - 0.5) / (0.5 + amount);
    let line = (-(dx / 0.22).powi(2)).exp() * (-(fy / 0.004).powi(2)).exp();
    let cone = (-(dx / (0.16 + fy * 0.8)).powi(2)).exp() * (-fy / 0.22).exp();
    (line * 2.0 + cone, (line * 2.0 + cone * 0.45).min(1.0))
}

fn grid_light(x: f32, y: f32) -> f32 {
    let d = y - 0.065 + 0.045 * (x * 9.0 + 0.5).sin();
    let crest = (-(d / 0.042).powi(2)).exp();
    let echo = (-((d - 0.11) / 0.064).powi(2)).exp();
    (0.32 + 0.58 * crest + 0.24 * echo) * blob(x, y, 0.84, 0.0, 0.49, 0.30)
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

    const SHAPES: [GlowShape; 5] = [
        GlowShape::Leak,
        GlowShape::Aurora,
        GlowShape::Lamp,
        GlowShape::DotGrid,
        GlowShape::Stars,
    ];

    fn style() -> GlowStyle {
        GlowStyle {
            hot: [0.9, 0.6, 0.2],
            deep: [0.5, 0.1, 0.05],
            strength: 1.0,
            glint: [1.0, 0.9, 0.8],
            tuning: 50,
            variant: 0,
            dark: true,
            accent_hue: 287.0,
            accent_share: 1.0,
            bg_lightness: 0.15,
        }
    }

    fn alpha(px: &[u8], w: u32, x: u32, y: u32) -> u8 {
        px[((y * w + x) * 4 + 3) as usize]
    }

    #[test]
    fn a_border_repeats_the_outermost_texels() {
        // 2 x 2 texels, each named by its alpha.
        let px: Vec<u8> = [1, 2, 3, 4]
            .into_iter()
            .flat_map(|a| [0, 0, 0, a])
            .collect();
        let (out, w, h) = repeat_border(&px, 2, 2);
        assert_eq!((w, h, out.len()), (4, 4, 64));
        let rows: Vec<Vec<u8>> = (0..h)
            .map(|y| (0..w).map(|x| alpha(&out, w, x, y)).collect())
            .collect();
        assert_eq!(
            rows,
            [[1, 1, 2, 2], [1, 1, 2, 2], [3, 3, 4, 4], [3, 3, 4, 4]]
        );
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
    fn each_adjustment_changes_its_backdrop() {
        let low = GlowStyle {
            tuning: 0,
            ..style()
        };
        let high = GlowStyle {
            tuning: 100,
            ..style()
        };
        for shape in SHAPES {
            if shape == GlowShape::DotGrid {
                assert!(grid_spacing(&high) < grid_spacing(&low));
                continue;
            }
            let a = paint(shape, &low, 180);
            let b = paint(shape, &high, 180);
            assert!(a != b, "{shape:?} ignores its adjustment");
            if shape == GlowShape::Stars {
                // A denser sky adds stars without moving or dimming the original ones.
                assert!(
                    a.as_chunks::<4>()
                        .0
                        .iter()
                        .zip(b.as_chunks::<4>().0)
                        .all(|(p, q)| p[3] <= q[3])
                );
                assert!(b == paint(shape, &high, 180));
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

    #[test]
    fn every_aurora_variant_renders_distinctly_fades_out_and_follows_accent() {
        use crate::theme::{Surface, ThemePreset};
        let (w, h) = (180, (180.0 * ASPECT).round() as u32);
        let count = GlowShape::Aurora.variants().len() as u8;
        assert_eq!(count, 5);
        let midnight = GlowStyle::of(&ThemePreset::DEFAULT.theme(Surface::Opaque), 1.0);
        let crimson = GlowStyle::of(&ThemePreset::ALL[2].theme(Surface::Opaque), 1.0);
        let mut rendered = Vec::new();
        for variant in 0..count {
            let s = GlowStyle {
                variant,
                ..midnight
            };
            let px = paint(GlowShape::Aurora, &s, w);
            for y in 0..h {
                assert!(alpha(&px, w, 0, y) <= 1, "Aurora v{variant} left at {y}");
            }
            for x in 0..w {
                assert!(
                    alpha(&px, w, x, h - 1) <= 1,
                    "Aurora v{variant} bottom at {x}"
                );
            }
            let low = paint(GlowShape::Aurora, &GlowStyle { tuning: 0, ..s }, w);
            let high = paint(GlowShape::Aurora, &GlowStyle { tuning: 100, ..s }, w);
            assert_ne!(low, high, "Aurora v{variant} ignores tuning");

            let alt = paint(GlowShape::Aurora, &GlowStyle { variant, ..crimson }, w);
            assert_ne!(px, alt, "Aurora v{variant} ignores accent colour");
            rendered.push(px);
        }
        for i in 0..rendered.len() {
            for j in (i + 1)..rendered.len() {
                assert_ne!(
                    rendered[i], rendered[j],
                    "Aurora variants {i} and {j} are identical"
                );
            }
        }
    }

    #[test]
    fn ambient_and_sidebar_bleed_are_derived_from_the_top_glow() {
        let (w, h) = (180, (180.0 * ASPECT).round() as u32);
        for shape in SHAPES {
            let s = style();
            let top = paint(shape, &s, w);
            let pal = sample_ambient(&top, w, h, &s);
            let ambient = paint_ambient(shape, &s, &pal, 96, 72);
            assert_eq!(ambient.len(), 96 * 72 * 4);
            // Top edge of the lower ambient wash stays clear so it never muddies the top glow.
            for x in 0..96 {
                assert_eq!(alpha(&ambient, 96, x, 0), 0, "{shape:?} top row at {x}");
            }
            // Lower half has visible bounce/echo.
            let max_lower = ambient[(96 * 36 * 4)..]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| p[3])
                .max()
                .unwrap_or(0);
            assert!(
                max_lower > 10,
                "{shape:?} lower ambient too faint: {max_lower}"
            );

            let bleed = paint_sidebar_bleed(&s, &pal, 48, 96);
            assert_eq!(bleed.len(), 48 * 96 * 4);
            // Right edge (adjacent to the content card) is brighter than the far left edge.
            assert!(alpha(&bleed, 48, 47, 12) > alpha(&bleed, 48, 0, 12));
        }
    }

    #[test]
    fn dot_grid_texture_renders_dots_and_follows_density() {
        let low = GlowStyle {
            tuning: 0,
            ..style()
        };
        let high = GlowStyle {
            tuning: 100,
            ..style()
        };
        let (a, w, h) = paint_dot_grid(&low, 320.0, 320.0 * ASPECT, 1.0, false);
        let (b, w2, h2) = paint_dot_grid(&high, 320.0, 320.0 * ASPECT, 1.0, false);
        assert_eq!((w, h), (w2, h2));
        assert_eq!(a.len(), (w * h * 4) as usize);
        assert_ne!(a, b);
        // Lit upper-right region has visibly brighter pixels than the faded left edge.
        let peak_right = a
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(i, _)| (i % w as usize) > (w as usize * 3 / 4) && (i / w as usize) < 40)
            .map(|(_, p)| p[3])
            .max()
            .unwrap_or(0);
        assert!(peak_right > 100, "peak_right={peak_right}");
        for y in 0..h {
            assert!(alpha(&a, w, 0, y) <= 2, "left edge at {y}");
        }
    }
}
