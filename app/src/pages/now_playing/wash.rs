//! The picture of what is in the middle, blurred, behind the whole Now Playing page (NP-01).

use std::sync::Arc;

use gpui::{
    AnimationExt as _, AnyElement, Bounds, Corners, Hsla, ImageSource, IntoElement,
    ParentElement as _, Pixels, RenderImage, Styled as _, Window, canvas, div, px, size,
};
use seiton_ui::clip::{inner_radius, layer};
use seiton_ui::frost::faded_out;
use seiton_ui::motion::{EASE, MotionSpec};
use seiton_ui::theme::layout;

/// How much of the picture shows at the top of the page; it is gone at the bottom. With this the
/// text on it is readable on any picture.
const STRENGTH: f32 = 0.33;
const CROSSFADE: MotionSpec = MotionSpec::new(500, EASE);

#[derive(Default)]
pub(super) struct Wash {
    shown: Option<Arc<RenderImage>>,
    before: Option<Arc<RenderImage>>,
    /// Tells one crossfade from the next.
    turn: usize,
}

impl Wash {
    /// Fade to `image`; without one yet, the last stays.
    pub fn show(&mut self, image: Option<ImageSource>) {
        let Some(ImageSource::Render(image)) = image else {
            return;
        };
        if !self.shown.as_ref().is_some_and(|s| Arc::ptr_eq(s, &image)) {
            self.before = self.shown.replace(image);
            self.turn += 1;
        }
    }

    /// To lie under everything on the page. The picture is translucent and the panel, dark or
    /// light, keeps it down; it also covers the app's own glow, which would colour it.
    pub fn layer(&self, panel: Hsla, reduced_motion: bool) -> impl IntoElement + use<> {
        let fade = |image: &Option<Arc<RenderImage>>, id: &'static str, comes: bool| {
            let el = div().absolute().inset_0().child(picture(image.clone()?));
            Some(if reduced_motion {
                el.opacity(f32::from(u8::from(comes))).into_any_element()
            } else {
                el.with_animation((id, self.turn), CROSSFADE.animation(), move |el, t| {
                    el.opacity(if comes { t } else { 1.0 - t })
                })
                .into_any_element()
            })
        };
        let layers: [Option<AnyElement>; 2] = [
            fade(&self.before, "np-wash-out", false),
            fade(&self.shown, "np-wash-in", true),
        ];
        layer(inner_radius(layout::PANEL_RADIUS, 1.0))
            .bg(panel)
            .child(faded_out(
                div()
                    .size_full()
                    .relative()
                    .opacity(STRENGTH)
                    .children(layers.into_iter().flatten()),
            ))
    }
}

fn picture(image: Arc<RenderImage>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |at, (), window: &mut Window, _| {
            let fitted = covering(at, &image);
            let corners = Corners::all(px(inner_radius(layout::PANEL_RADIUS, 1.0)));
            let _ = window.paint_image_fitted(at, fitted, corners, image, 0, false);
        },
    )
    .size_full()
}

/// Where the few pixels of `image` go to cover `at`, all but the outermost: gpui smooths those
/// into whichever picture lies next to them, which would show as a line along the edge (#441).
fn covering(at: Bounds<Pixels>, image: &RenderImage) -> Bounds<Pixels> {
    let texels = image.size(0).map(|n| (n.0 as f32).max(3.0));
    let inside = texels.map(|n| n - 2.0);
    let k =
        (f32::from(at.size.width) / inside.width).max(f32::from(at.size.height) / inside.height);
    Bounds::centered_at(
        at.center(),
        size(px(texels.width * k), px(texels.height * k)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{hsla, point};
    use seiton_ui::theme::{Theme, contrast, mix};

    #[test]
    fn the_edge_of_the_picture_stays_out_of_sight() {
        let image = RenderImage::new(vec![image::Frame::new(image::RgbaImage::new(30, 17))]);
        for (w, h) in [(1082.0, 816.0), (840.0, 535.0), (2400.0, 900.0)] {
            let at = Bounds::new(point(px(238.0), px(38.0)), size(px(w), px(h)));
            let all = covering(at, &image);
            let texel = f32::from(all.size.width) / 30.0;
            assert!(f32::from(at.left() - all.left()) >= texel - 0.1);
            assert!(f32::from(at.top() - all.top()) >= texel - 0.1);
        }
    }

    /// On the worst picture: white in the dark, black in the light.
    #[test]
    fn text_on_it_is_readable() {
        for (theme, worst) in [(Theme::dark(), 1.0), (Theme::light(), 0.0)] {
            // The title of an episode, as high as it ever is: at a fifth of the page.
            let under = mix(
                theme.bg,
                hsla(theme.bg.h, theme.bg.s, worst, 1.0),
                STRENGTH * 0.8,
            );
            for text in [theme.text, super::super::title_color(&theme)] {
                assert!(contrast(text, under) >= 4.5, "{}", contrast(text, under));
            }
            // The times beside the bar.
            let under = mix(
                theme.bg,
                hsla(theme.bg.h, theme.bg.s, worst, 1.0),
                STRENGTH * 0.4,
            );
            assert!(contrast(theme.text_muted, under) >= 4.5);
        }
    }
}
