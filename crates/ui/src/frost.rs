//! Frosted glass and scroll edge fades (UI-02, UI-08), both built on primitives that only the
//! zeronsh/zui gpui fork provides (`paint_backdrop_blur`, `with_edge_fade`).

use gpui::{
    AnyElement, App, Bounds, Corners, EdgeFade, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, ScrollHandle, Window, px,
};

use crate::theme::{Theme, layout};

/// Wrap a floating card so its whole subtree paints inside one scene layer with
/// a backdrop blur painted first. One layer keeps the blur/content order
/// structural: a hover repaint elsewhere can never slip a border under the blur.
/// `corner_radius` must match the card's own rounding.
pub fn frosted(corner_radius: f32, child: impl IntoElement) -> Frosted {
    Frosted {
        corner_radius,
        blur_radius: layout::MENU_BLUR,
        child: child.into_any_element(),
    }
}

/// See [`frosted`].
pub struct Frosted {
    corner_radius: f32,
    blur_radius: f32,
    child: AnyElement,
}

impl Element for Frosted {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if Theme::of(cx).is_frost() {
            window.paint_layer(bounds, |window| {
                window.paint_backdrop_blur(
                    bounds,
                    Corners::all(px(self.corner_radius)),
                    px(self.blur_radius),
                );
                self.child.paint(window, cx);
            });
        } else {
            self.child.paint(window, cx);
        }
    }
}

impl IntoElement for Frosted {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

/// Fade a hero banner out to transparent towards its bottom edge over its whole
/// height, so it melts into whatever lies under the page (a translucent panel, the
/// background glow of UI-27) instead of ending on an opaque fill.
pub fn faded_out(child: impl IntoElement) -> FadedOut {
    FadedOut {
        sides: None,
        child: child.into_any_element(),
    }
}

/// Fade a child to transparent over `band` px at its left and right edge.
pub fn sides_faded(band: f32, child: impl IntoElement) -> FadedOut {
    FadedOut {
        sides: Some(band),
        ..faded_out(child)
    }
}

/// See [`faded_out`] and [`sides_faded`].
pub struct FadedOut {
    sides: Option<f32>,
    child: AnyElement,
}

impl Element for FadedOut {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let fade = Some(EdgeFade {
            bounds,
            band: self.sides.map_or(bounds.size.height, px),
            band_top: None,
            band_bottom: None,
            top: false,
            bottom: self.sides.is_none(),
            left: self.sides.is_some(),
            right: self.sides.is_some(),
        });
        window.with_edge_fade(fade, |window| self.child.paint(window, cx));
    }
}

impl IntoElement for FadedOut {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

/// Fade a scrolling child into the background at whichever of its top/bottom
/// edges still have hidden overflow, following `handle`. Text fades per pixel
/// (a true gradient), unlike whole-row opacity.
pub fn edge_faded(handle: &ScrollHandle, child: impl IntoElement) -> EdgeFaded {
    EdgeFaded {
        handle: handle.clone(),
        band: layout::FADE_BAND,
        sides: None,
        child: child.into_any_element(),
    }
}

/// [`edge_faded`] for a part of the page that also moves sideways: it fades at the top and
/// bottom like the rest of the page (`handle`) and, over `sides` px, at its left and right
/// edge. Fades do not add up, so this one replaces the page's.
pub fn strip_faded(
    handle: &ScrollHandle,
    sides: Option<f32>,
    child: impl IntoElement,
) -> EdgeFaded {
    EdgeFaded {
        sides,
        ..edge_faded(handle, child)
    }
}

/// See [`edge_faded`].
pub struct EdgeFaded {
    handle: ScrollHandle,
    band: f32,
    sides: Option<f32>,
    child: AnyElement,
}

impl EdgeFaded {
    /// Ramp height in px (default [`layout::FADE_BAND`]).
    pub fn band(mut self, band: f32) -> Self {
        self.band = band;
        self
    }
}

impl Element for EdgeFaded {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let scrolled = -f32::from(self.handle.offset().y);
        let max_scroll = f32::from(self.handle.max_offset().y);
        let mut fade = EdgeFade {
            bounds,
            band: px(self.band),
            band_top: None,
            band_bottom: None,
            top: scrolled > 1.0,
            bottom: scrolled < max_scroll - 1.0,
            left: false,
            right: false,
        };
        if let Some(sides) = self.sides {
            let page = self.handle.bounds();
            fade.bounds.origin.y = page.origin.y;
            fade.bounds.size.height = page.size.height;
            fade.band = px(sides);
            (fade.band_top, fade.band_bottom) = (Some(px(self.band)), Some(px(self.band)));
            (fade.left, fade.right) = (true, true);
        }
        window.with_edge_fade(Some(fade), |window| self.child.paint(window, cx));
    }
}

impl IntoElement for EdgeFaded {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}
