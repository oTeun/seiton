//! The background glow layer (UI-27): accent light behind the top of every page. The
//! texture is painted once per theme, style and strength and kept until one changes.

use std::sync::Arc;

use gpui::{
    AnyElement, App, ImageSource, IntoElement as _, ObjectFit, ParentElement as _, RenderImage,
    Styled as _, StyledImage as _, div, img, px,
};
use seiton_store::settings::{BackgroundStyle, GlowStrength};
use seiton_ui::glow::{GlowShape, GlowStyle, paint};
use seiton_ui::theme::Theme;

#[derive(Default)]
pub struct GlowCache {
    current: Option<(GlowShape, GlowStyle, Arc<RenderImage>)>,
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

impl GlowCache {
    /// The glow for the settings in `theme`, placed against the top of its (relative)
    /// parent; `None` while the style is None.
    pub fn layer(
        &mut self,
        theme: &Theme,
        style: BackgroundStyle,
        strength: GlowStrength,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let Some(shape) = shape_of(style) else {
            self.clear(cx);
            return None;
        };
        let glow = GlowStyle::of(
            theme,
            match strength {
                GlowStrength::Soft => 0.6,
                GlowStrength::Bright => 1.0,
            },
        );
        if self
            .current
            .as_ref()
            .is_none_or(|(s, g, _)| (*s, *g) != (shape, glow))
        {
            self.clear(cx);
            self.current = Some((shape, glow, render(shape, &glow)));
        }
        let image = self.current.as_ref()?.2.clone();
        let (w, h, scale) = shape.texture();
        let picture = div()
            .flex_none()
            .w(px(w as f32 * scale))
            .h(px(h as f32 * scale))
            .child(
                img(ImageSource::Render(image))
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            );
        let layer = div().absolute().top_0().left_0().right_0().flex();
        Some(
            if shape.centred() {
                layer.justify_center()
            } else {
                layer.justify_end()
            }
            .child(picture)
            .into_any_element(),
        )
    }

    fn clear(&mut self, cx: &mut App) {
        if let Some((_, _, old)) = self.current.take() {
            cx.drop_image(old, None);
        }
    }
}

fn render(shape: GlowShape, style: &GlowStyle) -> Arc<RenderImage> {
    let (w, h, _) = shape.texture();
    let mut px = paint(shape, style);
    // gpui takes BGRA.
    for p in px.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(w, h, px).expect("glow texture size");
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}
