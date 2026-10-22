//! Feedback for edited values (MOTION.md 4.7): a bar fill that eases to its new length and a
//! flash for text whose value changed. Both remember the last value per element id, so the
//! first frame of a page draws at rest and only a real change animates.

use std::time::Instant;

use gpui::{
    App, Bounds, Element, ElementId, GlobalElementId, Hsla, InspectorElementId, IntoElement,
    LayoutId, Pixels, Position, Style, Window, fill, px,
};

use crate::motion::{Animated, BASE, LONG};

/// A fill from the left edge that covers `ratio` of its parent and eases (over [`BASE`]) when
/// the ratio changes. Absolutely positioned: put it inside the bar's track.
pub fn eased_fill(id: impl Into<ElementId>, ratio: f32, color: Hsla) -> EasedFill {
    EasedFill {
        id: id.into(),
        ratio: ratio.clamp(0.0, 1.0),
        color,
    }
}

/// See [`eased_fill`].
pub struct EasedFill {
    id: ElementId,
    ratio: f32,
    color: Hsla,
}

impl IntoElement for EasedFill {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for EasedFill {
    type RequestLayoutState = f32;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, f32) {
        let mut style = Style {
            position: Position::Absolute,
            ..Default::default()
        };
        style.inset.top = px(0.0).into();
        style.inset.right = px(0.0).into();
        style.inset.bottom = px(0.0).into();
        style.inset.left = px(0.0).into();
        let reduced = cx.reduce_motion();
        let target = self.ratio;
        let shown = match global_id {
            Some(id) => window.with_element_state(id, |state: Option<Animated>, window| {
                let mut state = state.unwrap_or(Animated::new(target, BASE));
                state.set_target(target, reduced);
                let (v, moving) = state.value(reduced);
                if moving {
                    window.request_animation_frame();
                }
                (v, state)
            }),
            None => target,
        };
        (window.request_layout(style, [], cx), shown)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _shown: &mut f32,
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        shown: &mut f32,
        _prepaint: &mut (),
        window: &mut Window,
        _cx: &mut App,
    ) {
        if *shown <= 0.0 {
            return;
        }
        let mut b = bounds;
        b.size.width = bounds.size.width * shown.clamp(0.0, 1.0);
        let radius = bounds.size.height / 2.0;
        window.paint_quad(fill(b, self.color).corner_radii(radius));
    }
}

/// How strongly text whose value is `value` should show the accent (MOTION.md 4.7): 1 the
/// frame it changes, falling to 0 over [`LONG`]. 0 on the element's first frame, so opening a
/// page never flashes. Call while rendering, with an id unique on the page.
pub fn flash_amount<T: PartialEq + Clone + 'static>(
    id: impl Into<ElementId>,
    value: &T,
    window: &mut Window,
) -> f32 {
    window.with_global_id(id.into(), |gid, window| {
        window.with_element_state(gid, |state: Option<(T, Option<Instant>)>, window| {
            let (last, mut since) = match state {
                Some((last, since)) => (Some(last), since),
                None => (None, None),
            };
            if last.as_ref().is_some_and(|l| l != value) {
                since = Some(Instant::now());
            }
            let amount = since.map_or(0.0, |at| {
                let raw = at.elapsed().as_secs_f32() / LONG.total().as_secs_f32();
                if raw >= 1.0 {
                    0.0
                } else {
                    window.request_animation_frame();
                    1.0 - LONG.progress(raw)
                }
            });
            let since = since.filter(|_| amount > 0.0);
            (amount, (value.clone(), since))
        })
    })
}
