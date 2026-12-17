//! Rows of one height inside a page that scrolls as a whole: only the ones in view are built
//! (#258). `gpui::uniform_list` and `gpui::list` scroll themselves, so inside a
//! [`crate::scroll::scroll_column`] they would build every row.

use std::ops::Range;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Style, Window, point, px, relative, size,
};

/// Rows built above and below the visible ones.
const OVERDRAW: usize = 2;

type RenderRows = Box<dyn Fn(Range<usize>, &mut Window, &mut App) -> Vec<AnyElement>>;

/// `count` rows of `row_height`, as tall as all of them. `render` gets the range in view
/// (use `cx.processor`) and returns one element per row; each is laid out at the full width
/// and `row_height`.
pub fn windowed_rows(
    count: usize,
    row_height: Pixels,
    render: impl Fn(Range<usize>, &mut Window, &mut App) -> Vec<AnyElement> + 'static,
) -> WindowedRows {
    WindowedRows {
        count,
        row_height,
        render: Box::new(render),
        rows: Vec::new(),
    }
}

/// See [`windowed_rows`].
pub struct WindowedRows {
    count: usize,
    row_height: Pixels,
    render: RenderRows,
    /// The rows of this frame.
    rows: Vec<AnyElement>,
}

/// The rows to build when the list starts at `top` and `view` (both in window pixels) is
/// what its scroll container shows.
fn rows_in_view(count: usize, row_height: f32, top: f32, view: Range<f32>) -> Range<usize> {
    if count == 0 || row_height <= 0.0 || view.end <= view.start {
        return 0..0;
    }
    let bottom = top + row_height * count as f32;
    if view.end <= top || view.start >= bottom {
        return 0..0;
    }
    let first = ((view.start - top).max(0.0) / row_height).floor() as usize;
    let last = ((view.end - top) / row_height).ceil() as usize;
    first.saturating_sub(OVERDRAW)..(last + OVERDRAW).min(count)
}

impl Element for WindowedRows {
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
        let mut style = Style {
            flex_shrink: 0.0,
            ..Default::default()
        };
        style.size.width = relative(1.0).into();
        style.size.height = (self.row_height * self.count).into();
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let view = window.content_mask().bounds;
        let range = rows_in_view(
            self.count,
            f32::from(self.row_height),
            f32::from(bounds.top()),
            f32::from(view.top())..f32::from(view.bottom()),
        );
        if range.is_empty() {
            return;
        }
        let space = size(
            AvailableSpace::Definite(bounds.size.width),
            AvailableSpace::Definite(self.row_height),
        );
        self.rows = (self.render)(range.clone(), window, cx);
        for (row, ix) in self.rows.iter_mut().zip(range) {
            let origin = bounds.origin + point(px(0.0), self.row_height * ix);
            row.prepaint_as_root(origin, space, window, cx);
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        for row in &mut self.rows {
            row.paint(window, cx);
        }
    }
}

impl IntoElement for WindowedRows {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_rows_in_view_are_built() {
        // 1000 rows of 40 px starting 300 px down a view of 0..800.
        let rows = |top: f32| rows_in_view(1000, 40.0, top, 0.0..800.0);
        assert_eq!(rows(300.0), 0..15);
        // Scrolled so that row 100 is at the top.
        assert_eq!(rows(-4000.0), 98..122);
        // The end of the list, and a list wholly above or below the view.
        assert_eq!(rows(-39_800.0), 993..1000);
        assert_eq!(rows(-40_000.0), 0..0);
        assert_eq!(rows(800.0), 0..0);
        // Nothing to draw, or no room to draw it in.
        assert_eq!(rows_in_view(0, 40.0, 0.0, 0.0..800.0), 0..0);
        assert_eq!(rows_in_view(10, 40.0, 0.0, 800.0..800.0), 0..0);
        assert_eq!(rows_in_view(10, 0.0, 0.0, 0.0..800.0), 0..0);
    }

    #[test]
    fn short_lists_are_built_whole() {
        assert_eq!(rows_in_view(3, 40.0, 100.0, 0.0..800.0), 0..3);
    }
}
