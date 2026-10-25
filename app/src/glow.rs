//! The background glow layer (UI-27): accent light behind the top of every page.
//!
//! The light fills the content card's width and keeps its proportions, so it looks the same
//! on any window size and display scale (#181). Its texture is painted off the UI thread
//! whenever the theme, style, strength or texture size changes; the previous one stays on
//! screen until the new one is ready, so dragging the accent picker never stutters.

use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Corners, IntoElement as _, RenderImage,
    Styled as _, Window, canvas, point, px, size,
};
use seiton_store::settings::{BackgroundStyle, GlowStrength};
use seiton_ui::glow::{
    ASPECT, GRID_DOT, GRID_SPACING, GlowShape, GlowStyle, grid_dot, paint, texture_size,
};
use seiton_ui::theme::Theme;

use crate::shell::Shell;

/// What a texture was painted for.
#[derive(Clone, Copy, PartialEq)]
struct Key {
    shape: GlowShape,
    style: GlowStyle,
    width: u32,
}

#[derive(Default)]
pub struct GlowCache {
    shown: Option<(Key, Arc<RenderImage>)>,
    /// Being painted in the background.
    pending: Option<Key>,
}

/// The shape a setting paints; `None` draws nothing.
pub fn shape_of(style: BackgroundStyle) -> Option<GlowShape> {
    match style {
        BackgroundStyle::None => None,
        BackgroundStyle::LightLeak => Some(GlowShape::Leak),
        BackgroundStyle::Aurora => Some(GlowShape::Aurora),
        BackgroundStyle::Lamp => Some(GlowShape::Lamp),
        BackgroundStyle::DotGrid => Some(GlowShape::DotGrid),
    }
}

/// Where the glow goes in a card of `card` bounds: the full width, [`ASPECT`] of it down,
/// but no further than the card's upper 85 % (a wide, short card stretches it a little
/// rather than losing its fade-out).
fn glow_bounds(card: Bounds<gpui::Pixels>) -> Bounds<gpui::Pixels> {
    let w = f32::from(card.size.width);
    let h = (w * ASPECT).min(f32::from(card.size.height) * 0.85);
    Bounds::new(card.origin, size(px(w), px(h)))
}

impl GlowCache {
    /// The glow for the settings in `theme`, filling its (relative) parent; `None` while the
    /// style is None.
    pub fn layer(
        &mut self,
        theme: &Theme,
        style: BackgroundStyle,
        strength: GlowStrength,
        window: &Window,
        cx: &mut Context<Shell>,
    ) -> Option<AnyElement> {
        let Some(shape) = shape_of(style) else {
            self.clear(cx);
            self.pending = None;
            return None;
        };
        let glow = GlowStyle::of(
            theme,
            match strength {
                GlowStrength::Soft => 0.6,
                GlowStrength::Bright => 1.0,
            },
        );
        // The card is most of the window; its exact width only matters in texture-size steps.
        let device_width = f32::from(window.viewport_size().width) * window.scale_factor();
        let key = Key {
            shape,
            style: glow,
            width: texture_size(device_width).0,
        };
        let current = self.shown.as_ref().is_some_and(|(k, _)| *k == key);
        if !current && self.pending != Some(key) {
            self.pending = Some(key);
            let paint = cx.background_spawn(async move { render(key) });
            cx.spawn(async move |this, cx| {
                let image = paint.await;
                let _ = this.update(cx, |shell, cx| {
                    if shell.glow.pending == Some(key) {
                        shell.glow.pending = None;
                        shell.glow.clear(cx);
                        shell.glow.shown = Some((key, image));
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        // Until the first texture is ready only the dots (if any) show.
        let image = self
            .shown
            .as_ref()
            .filter(|(k, _)| k.shape == shape)
            .map(|(_, image)| image.clone());
        Some(
            canvas(
                |_, _, _| {},
                move |card, (), window, _| {
                    let at = glow_bounds(card);
                    if let Some(image) = image {
                        let _ = window.paint_image(at, Corners::default(), image, 0, false);
                    }
                    if shape == GlowShape::DotGrid {
                        paint_dots(card, at, &glow, window);
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .into_any_element(),
        )
    }

    fn clear(&mut self, cx: &mut App) {
        if let Some((_, old)) = self.shown.take() {
            cx.drop_image(old, None);
        }
    }
}

/// The dot grid's dots, on a fixed logical-pixel grid from the card's top-left corner so
/// they stay round and crisp at any size and scale.
fn paint_dots(
    card: Bounds<gpui::Pixels>,
    at: Bounds<gpui::Pixels>,
    glow: &GlowStyle,
    window: &mut Window,
) {
    let (w, h) = (f32::from(at.size.width), f32::from(at.size.height));
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let (cols, rows) = ((w / GRID_SPACING) as usize, (h / GRID_SPACING) as usize);
    for row in 0..rows {
        let y = (row as f32 + 0.5) * GRID_SPACING;
        for col in 0..cols {
            let x = (col as f32 + 0.5) * GRID_SPACING;
            // The same point in texture widths, as if the glow were stretched over the card.
            let (fx, fy) = (x / w, y / h * ASPECT);
            let Some((alpha, [r, g, b])) = grid_dot(glow, fx, fy) else {
                continue;
            };
            let origin = point(
                card.origin.x + px(x - GRID_DOT / 2.0),
                card.origin.y + px(y - GRID_DOT / 2.0),
            );
            window.paint_quad(gpui::quad(
                Bounds::new(origin, size(px(GRID_DOT), px(GRID_DOT))),
                px(GRID_DOT / 2.0),
                gpui::Hsla::from(gpui::Rgba { r, g, b, a: alpha }),
                px(0.0),
                gpui::transparent_black(),
                Default::default(),
            ));
        }
    }
}

fn render(key: Key) -> Arc<RenderImage> {
    let (w, h) = (key.width, (key.width as f32 * ASPECT).round() as u32);
    let mut px = paint(key.shape, &key.style, w);
    // gpui takes BGRA.
    for p in px.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(w, h, px).expect("glow texture size");
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}
