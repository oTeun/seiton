//! Text that shows itself in full on hover while it is cut off, like a browser does (UI-07).

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::panic::Location;

use gpui::{
    App, Bounds, Div, Element, ElementId, GlobalElementId, InspectorElementId,
    InteractiveElement as _, IntoElement, LayoutId, ParentElement as _, Pixels, SharedString,
    Stateful, Styled as _, StyledText, TextLayout, Window, div,
};

use crate::dialog::{menu_tooltip, text_tooltip};

/// A string for a truncating or line-clamped parent: `div().truncate().child(cut_text(title))`.
/// Its tooltip has the whole string, and only exists while the string does not fit.
///
/// Its element id is the call site plus the text, so repeated rows that can hold the same text
/// need an id of their own. Leave it out where a surrounding tooltip already has the whole text
/// and more: the inner tooltip wins.
#[track_caller]
pub fn cut_text(text: impl Into<SharedString>) -> CutText {
    let text = text.into();
    let mut key = DefaultHasher::new();
    Location::caller().hash(&mut key);
    text.hash(&mut key);
    let styled = StyledText::new(text.clone());
    CutText {
        tip: text.clone(),
        in_menu: false,
        layout: styled.layout().clone(),
        el: div()
            .id(ElementId::NamedInteger("cut-text".into(), key.finish()))
            .min_w_0()
            .child(styled),
        text,
    }
}

pub struct CutText {
    text: SharedString,
    tip: SharedString,
    in_menu: bool,
    layout: TextLayout,
    el: Stateful<Div>,
}

impl CutText {
    /// Show `tip` instead of the string itself, where that is only a part of the whole.
    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = tip.into();
        self
    }

    /// For text inside a menu or popover card (see [`menu_tooltip`]).
    pub fn in_menu(mut self) -> Self {
        self.in_menu = true;
        self
    }
}

impl IntoElement for CutText {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for CutText {
    type RequestLayoutState = <Stateful<Div> as Element>::RequestLayoutState;
    type PrepaintState = <Stateful<Div> as Element>::PrepaintState;

    fn id(&self) -> Option<ElementId> {
        Element::id(&self.el)
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        Element::source_location(&self.el)
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.el.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        // The text is measured by now: what was laid out differs from the string when it was cut.
        if self.layout.text() != self.text.as_ref() {
            let tip = self.tip.clone();
            if self.in_menu {
                self.el.interactivity().tooltip(menu_tooltip(tip));
            } else {
                self.el.interactivity().tooltip(text_tooltip(tip));
            }
        }
        self.el
            .prepaint(id, inspector_id, bounds, state, window, cx)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.el
            .paint(id, inspector_id, bounds, state, prepaint, window, cx);
    }
}
