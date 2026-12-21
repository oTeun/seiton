//! The background glow layer (UI-27): accent light behind the top of every page.
//!
//! The light fills the content card's width and keeps its proportions, so it looks the same
//! on any window size and display scale (#181). Its texture is painted off the UI thread
//! whenever the theme, style, strength or texture size changes; the previous one stays on
//! screen until the new one is ready, so dragging the accent picker never stutters.

use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Corners, IntoElement as _, Pixels,
    RenderImage, Styled as _, Window, canvas, point, px, size,
};
use seiton_store::settings::{AppearanceSettings, BackgroundStyle, GlowStrength};
use seiton_ui::glow::{
    ASPECT, GlowShape, GlowStyle, grid_dot, grid_spacing, paint, paint_ambient,
    paint_sidebar_bleed, sample_ambient, texture_size,
};
use seiton_ui::theme::Theme;

use crate::shell::Shell;

const PREVIEW_WIDTH: u32 = 180;
const AMBIENT_SIZE: (u32, u32) = (240, 168);
const SIDEBAR_SIZE: (u32, u32) = (64, 160);

/// Textures painted for one [`Key`]. Preview tiles only build `top`.
struct RenderedGlow {
    top: Arc<RenderImage>,
    ambient: Option<Arc<RenderImage>>,
    sidebar: Option<Arc<RenderImage>>,
}

/// What a texture was painted for.
#[derive(Clone, Copy, PartialEq)]
struct Key {
    shape: GlowShape,
    style: GlowStyle,
    width: u32,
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
    fn new(
        theme: &Theme,
        prefs: &AppearanceSettings,
        mode: BackgroundStyle,
        variant: Option<u8>,
        width: u32,
    ) -> Option<Self> {
        let shape = shape_of(mode)?;
        let strength = match prefs.glow_strength {
            GlowStrength::Soft => 0.6,
            GlowStrength::Bright => 1.0,
        };
        let mut style = GlowStyle::of(theme, strength);
        style.tuning = prefs.tuning(mode);
        style.variant = variant.unwrap_or_else(|| prefs.variant(mode));
        Some(Self {
            shape,
            style,
            width,
        })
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
        let prefs = &state.read(cx).settings.appearance;
        let width = texture_size(f32::from(window.viewport_size().width) * window.scale_factor()).0;
        let Some(key) = Key::new(theme, prefs, prefs.background_style, None, width) else {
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
                    let _ = window.paint_image(bounds, round, image, 0, false);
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
        let key = Key::new(theme, prefs, mode, None, PREVIEW_WIDTH)?;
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
        let key = Key::new(theme, prefs, mode, Some(variant), PREVIEW_WIDTH)?;
        Some(self.draw(key, slot, round, cx))
    }

    fn draw<T: 'static>(
        &mut self,
        key: Key,
        slot: impl FnOnce(&mut T) -> &mut GlowCache + 'static,
        round: Corners<Pixels>,
        cx: &mut Context<T>,
    ) -> AnyElement {
        let Key {
            shape,
            style: glow,
            width,
        } = key;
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
        // Until the first texture is ready only the dots (if any) show.
        let shown = self.shown.as_ref().filter(|(k, _)| k.shape == shape);
        let top = shown.map(|(_, g)| g.top.clone());
        let ambient = shown.and_then(|(_, g)| g.ambient.clone());
        canvas(
            |_, _, _| {},
            move |card, (), window, _| {
                let preview = width == PREVIEW_WIDTH;
                if !preview && let Some(ambient) = ambient {
                    let _ = window.paint_image(card, round, ambient, 0, false);
                }
                let at = if preview {
                    Bounds::new(card.origin, size(card.size.width, card.size.width * ASPECT))
                } else {
                    glow_bounds(card)
                };
                if let Some(image) = top {
                    let corners = seiton_ui::clip::corners_at(at, card, round);
                    let _ = window.paint_image(at, corners, image, 0, false);
                }
                if shape == GlowShape::DotGrid {
                    paint_dots(at, &glow, preview, window);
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

/// The dot grid's dots, on a fixed logical-pixel grid from the card's top-left corner so
/// they stay round and crisp at any size and scale.
fn paint_dots(at: Bounds<gpui::Pixels>, glow: &GlowStyle, preview: bool, window: &mut Window) {
    let (w, h) = (f32::from(at.size.width), f32::from(at.size.height));
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let scale = if preview { 0.38 } else { 1.0 };
    let spacing = grid_spacing(glow) * scale;
    let (cols, rows) = ((w / spacing) as usize, (h / spacing) as usize);
    for row in 0..rows {
        let y = (row as f32 + 0.5) * spacing;
        for col in 0..cols {
            let x = (col as f32 + 0.5) * spacing;
            // The same point in texture widths, as if the glow were stretched over the card.
            let (fx, fy) = (x / w, y / h * ASPECT);
            let Some((alpha, [r, g, b], diameter)) = grid_dot(glow, fx, fy) else {
                continue;
            };
            let diameter = diameter * scale;
            let origin = point(
                at.origin.x + px(x - diameter / 2.0),
                at.origin.y + px(y - diameter / 2.0),
            );
            window.paint_quad(gpui::quad(
                Bounds::new(origin, size(px(diameter), px(diameter))),
                px(diameter / 2.0),
                gpui::Hsla::from(gpui::Rgba { r, g, b, a: alpha }),
                px(0.0),
                gpui::transparent_black(),
                Default::default(),
            ));
        }
    }
}

fn to_render_image(mut px: Vec<u8>, w: u32, h: u32) -> Arc<RenderImage> {
    // gpui takes BGRA.
    for p in px.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(w, h, px).expect("glow texture size");
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

fn render(key: Key) -> RenderedGlow {
    let (w, h) = (key.width, (key.width as f32 * ASPECT).round() as u32);
    let top_px = paint(key.shape, &key.style, w);
    let (ambient, sidebar) = if key.width == PREVIEW_WIDTH {
        (None, None)
    } else {
        let palette = sample_ambient(&top_px, w, h, &key.style);
        // Only the styles picked for their lower echo (Aurora, Stars) light the lower card;
        // Leak, Lamp and the dot grid keep it flat. The flat ones still paint a (blank)
        // texture so the card's edge renders exactly as with an echo.
        let echo = matches!(key.shape, GlowShape::Aurora | GlowShape::Stars);
        let amb_px = if echo {
            paint_ambient(
                key.shape,
                &key.style,
                &palette,
                AMBIENT_SIZE.0,
                AMBIENT_SIZE.1,
            )
        } else {
            vec![0u8; AMBIENT_SIZE.0 as usize * AMBIENT_SIZE.1 as usize * 4]
        };
        let ambient = Some(to_render_image(amb_px, AMBIENT_SIZE.0, AMBIENT_SIZE.1));
        let side_px = paint_sidebar_bleed(&key.style, &palette, SIDEBAR_SIZE.0, SIDEBAR_SIZE.1);
        (
            ambient,
            Some(to_render_image(side_px, SIDEBAR_SIZE.0, SIDEBAR_SIZE.1)),
        )
    };
    RenderedGlow {
        top: to_render_image(top_px, w, h),
        ambient,
        sidebar,
    }
}
