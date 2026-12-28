//! The background glow layer (UI-27): accent light behind the top of every page.
//!
//! The light fills the content card's width and keeps its proportions, so it looks the same
//! on any window size and display scale (#181). Its texture is painted off the UI thread
//! whenever the theme, style, strength or texture size changes; the previous one stays on
//! screen until the new one is ready, so dragging the accent picker never stutters.

use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Corners, Edges, IntoElement as _, Pixels,
    RenderImage, Size, Styled as _, Window, canvas, px, size,
};
use seiton_store::settings::{AppearanceSettings, BackgroundStyle, GlowStrength};
use seiton_ui::glow::{
    ASPECT, GlowShape, GlowStyle, paint, paint_ambient, paint_dot_grid, paint_sidebar_bleed,
    repeat_border, sample_ambient, texture_size,
};
use seiton_ui::theme::{Theme, layout};

use crate::shell::Shell;

const PREVIEW_WIDTH: u32 = 180;
/// Logical width used when rasterizing a preview tile's dot grid.
const DOT_PREVIEW_W: u32 = 150;
const AMBIENT_SIZE: (u32, u32) = (240, 168);
const SIDEBAR_SIZE: (u32, u32) = (64, 160);

/// Textures painted for one [`Key`]. Preview tiles only build `top`.
struct RenderedGlow {
    top: Arc<RenderImage>,
    ambient: Option<Arc<RenderImage>>,
    sidebar: Option<Arc<RenderImage>>,
}

/// Cheap cache key holding raw theme/settings inputs so cache hits skip `GlowStyle::of`
/// (which runs 4× 20-step OKLCH binary searches).
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    shape: GlowShape,
    background: u32,
    accent: u32,
    dark: bool,
    bright: bool,
    tuning: u8,
    variant: u8,
    /// Texture width (for non-DotGrid) or logical card width (for DotGrid).
    width: u32,
    /// Logical card height for DotGrid (0 for other shapes, whose height is `width * ASPECT`).
    height: u32,
    /// Display scale in hundredths (used only by DotGrid for crisp rasterized dots).
    scale_x100: u16,
    preview: bool,
}

#[derive(Default)]
pub struct GlowCache {
    shown: Option<(Key, RenderedGlow)>,
    /// Being painted in the background.
    pending: Option<Key>,
}

/// The shape a setting paints; `None` draws nothing.
fn shape_of(style: BackgroundStyle) -> Option<GlowShape> {
    match style {
        BackgroundStyle::None => None,
        BackgroundStyle::LightLeak => Some(GlowShape::Leak),
        BackgroundStyle::Aurora => Some(GlowShape::Aurora),
        BackgroundStyle::Lamp => Some(GlowShape::Lamp),
        BackgroundStyle::DotGrid => Some(GlowShape::DotGrid),
        BackgroundStyle::Stars => Some(GlowShape::Stars),
    }
}

/// Where the glow goes in a card of `card` bounds: the full width, [`ASPECT`] of it down,
/// but no further than the card's upper 85 % (a wide, short card stretches it a little
/// rather than losing its fade-out).
fn glow_bounds(card: Bounds<Pixels>) -> Bounds<Pixels> {
    let w = f32::from(card.size.width);
    let h = (w * ASPECT).min(f32::from(card.size.height) * 0.85);
    Bounds::new(card.origin, size(px(w), px(h)))
}

impl Key {
    #[allow(clippy::too_many_arguments)]
    fn new(
        theme: &Theme,
        prefs: &AppearanceSettings,
        mode: BackgroundStyle,
        variant: Option<u8>,
        width: u32,
        height: u32,
        scale_x100: u16,
        preview: bool,
    ) -> Option<Self> {
        let shape = shape_of(mode)?;
        Some(Self {
            shape,
            background: theme.background,
            accent: theme.accent_pick,
            dark: theme.appearance.is_dark(),
            bright: matches!(prefs.glow_strength, GlowStrength::Bright),
            tuning: prefs.tuning(mode),
            variant: variant.unwrap_or_else(|| prefs.variant(mode)),
            width,
            height,
            scale_x100,
            preview,
        })
    }

    fn style(&self) -> GlowStyle {
        let strength = if self.bright { 1.0 } else { 0.6 };
        let mut style = GlowStyle::from_palette(self.background, self.accent, self.dark, strength);
        style.tuning = self.tuning;
        style.variant = self.variant;
        style
    }
}

impl GlowCache {
    /// The glow for the settings in `theme`, filling its (relative) parent, whose corners are
    /// `round`; `None` while the style is None.
    pub fn layer(
        &mut self,
        theme: &Theme,
        state: &gpui::Entity<crate::state::AppState>,
        round: Corners<Pixels>,
        window: &Window,
        cx: &mut Context<Shell>,
    ) -> Option<AnyElement> {
        let s = state.read(cx);
        let prefs = &s.settings.appearance;
        let mode = prefs.background_style;
        let vp = window.viewport_size();
        let scale = window.scale_factor();
        let (width, height, scale_x100) = if mode == BackgroundStyle::DotGrid {
            let sidebar_w = Shell::sidebar_width_at_rest(s, window);
            let card_w = (f32::from(vp.width) - sidebar_w - 8.0).max(200.0);
            let card_h = (f32::from(vp.height) - layout::TITLEBAR_HEIGHT - 24.0).max(160.0);
            let glow_h = (card_w * ASPECT).min(card_h * 0.85);
            // Quantize to 16 px steps so dragging the sidebar or window edge never thrashes.
            let q = |v: f32| (((v / 16.0).round().max(1.0)) as u32) * 16;
            (q(card_w), q(glow_h), (scale * 100.0).round() as u16)
        } else {
            (texture_size(f32::from(vp.width) * scale).0, 0, 0)
        };
        let Some(key) = Key::new(theme, prefs, mode, None, width, height, scale_x100, false) else {
            self.clear(cx);
            self.pending = None;
            return None;
        };
        Some(self.draw(key, |shell| &mut shell.glow, round, cx))
    }

    /// Subtle bleed layer for the left sidebar, reusing the cached texture built by [`layer`].
    /// It starts below the titlebar so the titlebar stays one continuous surface; `round` are
    /// the corners of the sidebar under it (the window's bottom-left, when its frame is
    /// rounded).
    pub fn sidebar_layer(&self, round: Corners<Pixels>) -> Option<AnyElement> {
        let image = self
            .shown
            .as_ref()
            .and_then(|(_, g)| g.sidebar.as_ref())
            .cloned()?;
        Some(
            canvas(
                |_, _, _| {},
                move |bounds, (), window, _| {
                    paint_texture(window, bounds, round, image);
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .into_any_element(),
        )
    }

    /// The tiles and page share the same renderer. Each tile caches just one small texture.
    /// `round` are the corners of the tile's picture.
    pub fn preview<T: 'static>(
        &mut self,
        theme: &Theme,
        prefs: &AppearanceSettings,
        mode: BackgroundStyle,
        slot: impl FnOnce(&mut T) -> &mut GlowCache + 'static,
        round: Corners<Pixels>,
        cx: &mut Context<T>,
    ) -> Option<AnyElement> {
        let (w, h, scale_x100) = if mode == BackgroundStyle::DotGrid {
            (
                DOT_PREVIEW_W,
                (DOT_PREVIEW_W as f32 * ASPECT).round() as u32,
                200,
            )
        } else {
            (PREVIEW_WIDTH, 0, 0)
        };
        let key = Key::new(theme, prefs, mode, None, w, h, scale_x100, true)?;
        Some(self.draw(key, slot, round, cx))
    }

    /// Render a preview tile for a specific style variation of `mode`.
    #[allow(clippy::too_many_arguments)]
    pub fn preview_variant<T: 'static>(
        &mut self,
        theme: &Theme,
        prefs: &AppearanceSettings,
        mode: BackgroundStyle,
        variant: u8,
        slot: impl FnOnce(&mut T) -> &mut GlowCache + 'static,
        round: Corners<Pixels>,
        cx: &mut Context<T>,
    ) -> Option<AnyElement> {
        let (w, h, scale_x100) = if mode == BackgroundStyle::DotGrid {
            (
                DOT_PREVIEW_W,
                (DOT_PREVIEW_W as f32 * ASPECT).round() as u32,
                200,
            )
        } else {
            (PREVIEW_WIDTH, 0, 0)
        };
        let key = Key::new(theme, prefs, mode, Some(variant), w, h, scale_x100, true)?;
        Some(self.draw(key, slot, round, cx))
    }

    fn draw<T: 'static>(
        &mut self,
        key: Key,
        slot: impl FnOnce(&mut T) -> &mut GlowCache + 'static,
        round: Corners<Pixels>,
        cx: &mut Context<T>,
    ) -> AnyElement {
        let Key { shape, preview, .. } = key;
        let current = self.shown.as_ref().is_some_and(|(k, _)| *k == key);
        // Coalesce drag events: on completion the next frame asks for the latest value.
        // Never enqueue a whole texture for every intermediate mouse position.
        if current {
            self.pending = None;
        } else if self.pending.is_none() {
            self.pending = Some(key);
            let paint = cx.background_spawn(async move { render(key) });
            cx.spawn(async move |this, cx| {
                let image = paint.await;
                let _ = this.update(cx, |owner, cx| {
                    let cache = slot(owner);
                    if cache.pending == Some(key) {
                        cache.pending = None;
                        cache.clear(cx);
                        cache.shown = Some((key, image));
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        let shown = self.shown.as_ref().filter(|(k, _)| k.shape == shape);
        let top = shown.map(|(_, g)| g.top.clone());
        let ambient = shown.and_then(|(_, g)| g.ambient.clone());
        canvas(
            |_, _, _| {},
            move |card, (), window, _| {
                if !preview && let Some(ambient) = ambient {
                    paint_texture(window, card, round, ambient);
                }
                let at = if preview {
                    Bounds::new(card.origin, size(card.size.width, card.size.width * ASPECT))
                } else {
                    glow_bounds(card)
                };
                if let Some(image) = top {
                    let corners = seiton_ui::clip::corners_at(at, card, round);
                    paint_texture(window, at, corners, image);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }

    fn clear(&mut self, cx: &mut App) {
        if let Some((_, old)) = self.shown.take() {
            cx.drop_image(old.top, None);
            if let Some(ambient) = old.ambient {
                cx.drop_image(ambient, None);
            }
            if let Some(sidebar) = old.sidebar {
                cx.drop_image(sidebar, None);
            }
        }
    }
}

/// Stretch a glow texture over `at`, leaving its border (see [`to_render_image`]) out.
fn paint_texture(
    window: &mut Window,
    at: Bounds<Pixels>,
    round: Corners<Pixels>,
    image: Arc<RenderImage>,
) {
    let with_border = with_border(at, image.size(0).map(|n| n.0));
    let _ = window.paint_image_fitted(at, with_border, round, image, 0, false);
}

/// Where a texture of `texels`, border included, goes for its inside to fill `at`.
fn with_border(at: Bounds<Pixels>, texels: Size<i32>) -> Bounds<Pixels> {
    let texel = |shown: Pixels, texels: i32| shown / (texels - 2).max(1) as f32;
    at.extend(Edges {
        top: texel(at.size.height, texels.height),
        bottom: texel(at.size.height, texels.height),
        left: texel(at.size.width, texels.width),
        right: texel(at.size.width, texels.width),
    })
}

/// The texture as gpui keeps it, with a border that repeats its outermost texels. gpui packs
/// images edge to edge and smooths across those edges, so without the border a stretched
/// texture ends in a line of whichever image lies next to it (#441).
fn to_render_image(px: &[u8], w: u32, h: u32) -> Arc<RenderImage> {
    let (mut px, w, h) = repeat_border(px, w, h);
    // gpui takes BGRA.
    for p in px.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(w, h, px).expect("glow texture size");
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

fn render(key: Key) -> RenderedGlow {
    let style = key.style();
    let (top_px, w, h) = if key.shape == GlowShape::DotGrid {
        paint_dot_grid(
            &style,
            key.width as f32,
            key.height as f32,
            f32::from(key.scale_x100) / 100.0,
            key.preview,
        )
    } else {
        let w = key.width;
        let h = (w as f32 * ASPECT).round() as u32;
        (paint(key.shape, &style, w), w, h)
    };
    let (ambient, sidebar) = if key.preview {
        (None, None)
    } else {
        let palette = sample_ambient(&top_px, w, h, &style);
        // Only the styles picked for their lower echo (Aurora, Stars) light the lower card;
        // Leak, Lamp and the dot grid keep it flat. The flat ones still paint a (blank)
        // texture so the card's edge renders exactly as with an echo.
        let echo = matches!(key.shape, GlowShape::Aurora | GlowShape::Stars);
        let amb_px = if echo {
            paint_ambient(key.shape, &style, &palette, AMBIENT_SIZE.0, AMBIENT_SIZE.1)
        } else {
            vec![0u8; AMBIENT_SIZE.0 as usize * AMBIENT_SIZE.1 as usize * 4]
        };
        let ambient = Some(to_render_image(&amb_px, AMBIENT_SIZE.0, AMBIENT_SIZE.1));
        let side_px = paint_sidebar_bleed(&style, &palette, SIDEBAR_SIZE.0, SIDEBAR_SIZE.1);
        (
            ambient,
            Some(to_render_image(&side_px, SIDEBAR_SIZE.0, SIDEBAR_SIZE.1)),
        )
    };
    RenderedGlow {
        top: to_render_image(&top_px, w, h),
        ambient,
        sidebar,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::point;

    #[test]
    fn the_border_of_a_texture_falls_just_outside() {
        let at = Bounds::new(point(px(12.0), px(40.0)), size(px(240.0), px(800.0)));
        let (w, h) = (SIDEBAR_SIZE.0 as i32 + 2, SIDEBAR_SIZE.1 as i32 + 2);
        let whole = with_border(at, size(w, h));
        // What `paint_image_fitted` cuts out of the texture: everything but one texel around.
        let from = |a: Pixels, b: Pixels, shown: Pixels, texels: i32| {
            (f32::from(a - b) / f32::from(shown) * texels as f32).round() as i32
        };
        assert_eq!(from(at.left(), whole.left(), whole.size.width, w), 1);
        assert_eq!(from(at.top(), whole.top(), whole.size.height, h), 1);
        assert_eq!(from(at.right(), whole.left(), whole.size.width, w), w - 1);
        assert_eq!(from(at.bottom(), whole.top(), whole.size.height, h), h - 1);
    }
}
