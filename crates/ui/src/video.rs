//! Video surface element for the built-in player (#407).
//!
//! Holds the latest BGRA frame as a GPUI [`RenderImage`], immediately releasing the previous GPU
//! atlas tile on each swap so memory stays flat during playback. Paints aspect-fit (letterboxed or
//! pillarboxed) over black and reports physical render dimensions back to the decoder on resize or
//! DPI scaling changes.

use std::sync::Arc;

use gpui::{
    App, Bounds, Corners, IntoElement, ParentElement as _, Pixels, Point, RenderImage, Size,
    Styled as _, black, canvas, div, px, size,
};

use crate::clip;

/// Holds the active decoded video frame for GPUI rendering and ensures old frames are dropped
/// from the GPU sprite atlas immediately.
#[derive(Default)]
pub struct VideoSurface {
    current: Option<Arc<RenderImage>>,
    dims: Option<(u32, u32)>,
    last_seq: u64,
}

impl VideoSurface {
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace the displayed frame with a new tightly packed BGRA8 buffer (`seq` is monotonic).
    /// Returns `true` when the frame changed.
    pub fn update(
        &mut self,
        width: u32,
        height: u32,
        bgra: Vec<u8>,
        seq: u64,
        cx: &mut App,
    ) -> bool {
        if seq <= self.last_seq || width == 0 || height == 0 {
            return false;
        }
        let Some(img) = image::RgbaImage::from_raw(width, height, bgra) else {
            return false;
        };
        let next = Arc::new(RenderImage::new(vec![image::Frame::new(img)]));
        if let Some(prev) = self.current.replace(next) {
            cx.drop_image(prev, None);
        }
        self.dims = Some((width, height));
        self.last_seq = seq;
        true
    }

    /// Release the current GPU texture (when stopping playback or leaving the player).
    pub fn clear(&mut self, cx: &mut App) {
        if let Some(prev) = self.current.take() {
            cx.drop_image(prev, None);
        }
        self.dims = None;
        self.last_seq = 0;
    }

    pub fn frame(&self) -> Option<Arc<RenderImage>> {
        self.current.clone()
    }

    pub fn dims(&self) -> Option<(u32, u32)> {
        self.dims
    }
}

/// Pure letterbox / pillarbox calculation fitting `src_w x src_h` inside `container`.
pub fn aspect_fit(container: Bounds<Pixels>, src_w: u32, src_h: u32) -> Bounds<Pixels> {
    let cw = f32::from(container.size.width);
    let ch = f32::from(container.size.height);
    if cw <= 0.0 || ch <= 0.0 || src_w == 0 || src_h == 0 {
        return container;
    }
    let scale = (cw / src_w as f32).min(ch / src_h as f32);
    let w = (src_w as f32 * scale).min(cw);
    let h = (src_h as f32 * scale).min(ch);
    let x = f32::from(container.origin.x) + (cw - w) * 0.5;
    let y = f32::from(container.origin.y) + (ch - h) * 0.5;
    Bounds {
        origin: Point::new(px(x), px(y)),
        size: size(px(w), px(h)),
    }
}

/// Render a video frame aspect-fit inside its parent container over a black backdrop.
///
/// `on_size` is invoked during prepaint with the container's physical pixel size (accounting for
/// DPI scaling) so the decoder can render at native display resolution without upscaling.
pub fn video_view(
    frame: Option<Arc<RenderImage>>,
    dims: Option<(u32, u32)>,
    radius: f32,
    on_size: impl Fn(u32, u32) + 'static,
) -> impl IntoElement {
    let el = div().size_full().bg(black());
    let el = if radius > 0.0 {
        el.rounded(px(radius))
    } else {
        el
    };
    el.child(
        canvas(
            move |bounds, window, _| {
                let scale = window.scale_factor();
                let pw = (f32::from(bounds.size.width) * scale).round().max(0.0) as u32;
                let ph = (f32::from(bounds.size.height) * scale).round().max(0.0) as u32;
                if pw >= 64 && ph >= 64 {
                    on_size(pw, ph);
                }
                bounds
            },
            move |bounds, _, window, _| {
                let Some(img) = frame.clone() else {
                    return;
                };
                let (w, h) = dims.unwrap_or_else(|| {
                    let s: Size<gpui::DevicePixels> = img.size(0);
                    (s.width.0.max(1) as u32, s.height.0.max(1) as u32)
                });
                let fitted = aspect_fit(bounds, w, h);
                let corners = if radius > 0.0 {
                    clip::corners_at(fitted, bounds, Corners::all(px(radius)))
                } else {
                    Corners::default()
                };
                let _ = window.paint_image(fitted, corners, img, 0, false);
            },
        )
        .size_full(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aspect_fit_letterboxes_and_pillarboxes() {
        let box_4_3 = Bounds {
            origin: Point::new(px(10.0), px(20.0)),
            size: size(px(800.0), px(600.0)),
        };
        let fitted = aspect_fit(box_4_3, 1920, 1080);
        assert!((f32::from(fitted.size.width) - 800.0).abs() < 0.5);
        assert!((f32::from(fitted.size.height) - 450.0).abs() < 0.5);
        assert!((f32::from(fitted.origin.x) - 10.0).abs() < 0.5);
        assert!((f32::from(fitted.origin.y) - 95.0).abs() < 0.5);

        let box_wide = Bounds {
            origin: Point::new(px(0.0), px(0.0)),
            size: size(px(1600.0), px(600.0)),
        };
        let fitted = aspect_fit(box_wide, 800, 600);
        assert!((f32::from(fitted.size.width) - 800.0).abs() < 0.5);
        assert!((f32::from(fitted.size.height) - 600.0).abs() < 0.5);
        assert!((f32::from(fitted.origin.x) - 400.0).abs() < 0.5);
    }
}
