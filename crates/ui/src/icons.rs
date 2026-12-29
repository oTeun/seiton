//! Embedded icon set and the gpui [`AssetSource`] that serves it.
//!
//! Most glyphs are **Solar Icons** (Linear weight) by 480 Design (R4IN80W),
//! licensed CC BY 4.0 (<https://creativecommons.org/licenses/by/4.0/>); see
//! `THIRD_PARTY_NOTICES.md`. `plus`, `minus`, `*-filled`, `bars`, `spinner`, `download`, `magnet`, `sort-asc`,
//! `sort-desc`, `days-*`, `smiley-*`, `skip-*` and `seek-*` are hand-drawn in the same linear style. gpui tints an SVG only with the
//! text colour set on the svg itself and skips painting it without one; [`Glyph`] falls back
//! to the inherited text colour, so an icon follows its button's colour and hover (#116).

use std::borrow::Cow;

use std::panic::Location;

use gpui::{
    App, AssetSource, Bounds, Element, ElementId, GlobalElementId, InspectorElementId,
    InteractiveElement, Interactivity, IntoElement, LayoutId, Pixels, Result, SharedString,
    StyleRefinement, Styled, Svg, Transformation, Window, px, svg,
};

macro_rules! icons {
    ($($variant:ident => $file:literal),+ $(,)?) => {
        /// Every icon Seiton draws.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Icon {
            $($variant),+
        }

        impl Icon {
            /// Every variant, for asset listing.
            pub const ALL: &'static [Icon] = &[$(Icon::$variant),+];

            /// Asset path handed to gpui's SVG renderer.
            pub const fn path(self) -> &'static str {
                match self {
                    $(Icon::$variant => concat!("icons/", $file, ".svg")),+
                }
            }

            const fn bytes(self) -> &'static [u8] {
                match self {
                    $(Icon::$variant => include_bytes!(concat!("../assets/icons/", $file, ".svg"))),+
                }
            }
        }
    };
}

icons! {
    Home => "home",
    List => "list",
    Grid => "widget",
    Calendar => "calendar",
    Days3 => "days-3",
    Days7 => "days-7",
    Search => "magnifer",
    History => "clock-circle",
    Folder => "folder",
    Settings => "settings",
    Sync => "refresh",
    Play => "action-play",
    PlayFilled => "play-filled",
    Pause => "pause",
    PauseFilled => "pause-filled",
    Stop => "stop",
    StopFilled => "stop-filled",
    Bars => "bars",
    SkipPrevious => "skip-previous",
    SkipNext => "skip-next",
    SeekBack => "seek-back",
    SeekForward => "seek-forward",
    VolumeHigh => "volume-high",
    VolumeMuted => "volume-muted",
    Subtitles => "subtitles",
    Theater => "theater",
    Fullscreen => "fullscreen",
    FullscreenExit => "fullscreen-exit",
    Close => "close",
    CloseCircle => "close-circle",
    WindowMinimize => "window-minimize",
    WindowMaximize => "window-maximize",
    WindowRestore => "window-restore",
    ChevronDown => "alt-arrow-down",
    ChevronUp => "alt-arrow-up",
    ChevronLeft => "alt-arrow-left",
    ChevronRight => "alt-arrow-right",
    ArrowLeft => "arrow-left",
    ArrowRight => "arrow-right",
    Plus => "plus",
    Minus => "minus",
    Star => "star",
    StarFilled => "star-filled",
    More => "more-horizontal",
    Filter => "tuning",
    Warning => "danger-triangle",
    Check => "check",
    Offline => "wifi-off",
    Info => "info-circle",
    Bell => "bell",
    Trash => "trash-bin-minimalistic",
    Cloud => "cloud",
    Download => "download",
    DownloadOff => "download-off",
    Replace => "replace",
    Magnet => "magnet",
    User => "user-circle",
    SidebarLeft => "sidebar-minimalistic-left",
    Spinner => "spinner",
    Copy => "copy",
    Link => "link",
    SortAsc => "sort-asc",
    SortDesc => "sort-desc",
    SmileySad => "smiley-sad",
    SmileyNeutral => "smiley-neutral",
    SmileyHappy => "smiley-happy",
}

/// An SVG element for `icon`, `16px` square; chain `.size(..)` / `.text_color(..)`.
/// Without `.text_color(..)` it takes the parent's text colour.
pub fn icon(icon: Icon) -> Glyph {
    Glyph(svg().path(icon.path()).size(px(16.0)).flex_none())
}

/// An icon's [`Svg`] that paints in the inherited text colour when it has none of its own.
pub struct Glyph(Svg);

impl Glyph {
    /// See [`Svg::with_transformation`].
    pub fn with_transformation(self, transformation: Transformation) -> Self {
        Self(self.0.with_transformation(transformation))
    }
}

impl Element for Glyph {
    type RequestLayoutState = <Svg as Element>::RequestLayoutState;
    type PrepaintState = <Svg as Element>::PrepaintState;

    fn id(&self) -> Option<ElementId> {
        Element::id(&self.0)
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        Element::source_location(&self.0)
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.0.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.0
            .prepaint(id, inspector_id, bounds, request_layout, window, cx)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        // The parent's text style (hover included) is on the window's stack while it paints
        // its children.
        let style = self.0.style();
        if style.text.color.is_none() {
            style.text.color = Some(window.text_style().color);
        }
        self.0.paint(
            id,
            inspector_id,
            bounds,
            request_layout,
            prepaint,
            window,
            cx,
        )
    }
}

impl IntoElement for Glyph {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Styled for Glyph {
    fn style(&mut self) -> &mut StyleRefinement {
        self.0.style()
    }
}

impl InteractiveElement for Glyph {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.0.interactivity()
    }
}

/// Serves the embedded icons to gpui.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(Icon::ALL
            .iter()
            .find(|icon| icon.path() == path)
            .map(|icon| Cow::Borrowed(icon.bytes())))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(Icon::ALL
            .iter()
            .filter(|icon| icon.path().starts_with(path))
            .map(|icon| SharedString::from(icon.path()))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_served_and_is_svg() {
        for icon in Icon::ALL {
            let bytes = Assets.load(icon.path()).unwrap().expect("embedded");
            assert!(bytes.starts_with(b"<svg"), "{:?}", icon);
        }
        assert!(Assets.load("icons/nope.svg").unwrap().is_none());
    }
}
