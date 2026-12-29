//! One episode card (#144): 16:9 art with the number badge, progress bar and one action ring,
//! then two title lines and a meta line. Data in, element out, like [`crate::anime`]: the app
//! attaches the click rules, the menu, the tooltip, the shake and the sync icon's Retry. No app
//! logic here. The large cards of Now Playing's carousel share its parts.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, BoxShadow, Corners, Div, Element, ElementId, GlobalElementId, Hsla,
    ImageSource, InspectorElementId, IntoElement, LayoutId, ObjectFit, ParentElement as _,
    PathBuilder, Pixels, RenderImage, SharedString, Styled as _, StyledImage as _, Window, canvas,
    div, img, linear_color_stop, linear_gradient, point, prelude::FluentBuilder as _, px, size,
};

use crate::hover::blend;
use crate::icons::{Icon, icon};
use crate::theme::{Theme, grey, layout};
use crate::typography::ui_size;

/// Art height over width.
pub const ART_ASPECT: f32 = 9.0 / 16.0;
/// Narrowest card; the page picks its columns from this.
pub const MIN_CARD_W: f32 = 200.0;
/// Space between columns and between rows of cards.
pub const GAP_X: f32 = 14.0;
pub const GAP_Y: f32 = 18.0;
/// Column counts that divide a page of 15 into whole rows.
pub const COLUMNS: [usize; 2] = [3, 5];
pub const ART_RADIUS: f32 = 8.0;
const RING: f32 = 46.0;
/// What is left of the picture there of an episode that is not in the library.
const MISSING: f32 = 0.45;
/// How much the art grows on hover.
const ZOOM: f32 = 0.07;
/// Width of the ring that shows how much is there.
const LOADING_RING: f32 = 3.0;
/// Height of the watched / resume bar along the art's foot.
const BAR_H: f32 = 3.0;

/// What a click on the card does, shown by the ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EpisodeAction {
    /// The file is in the library: play (or resume) it.
    Play,
    /// Aired without a file: download it.
    Download,
    /// Not aired yet: the clock, and a shake.
    NotAired,
    /// A release is searched for.
    Searching,
    /// It downloads: pause, and go on.
    Pause,
    Resume,
    /// It waits for the user to start it: amber, as "On hold" on the Torrents page.
    Held,
    /// The download failed.
    Retry,
    /// Nothing to do but wait: no ring.
    Wait,
}

impl EpisodeAction {
    fn glyph(self) -> Option<Icon> {
        match self {
            EpisodeAction::Play => Some(Icon::Play),
            EpisodeAction::Download => Some(Icon::Download),
            EpisodeAction::NotAired => Some(Icon::History),
            EpisodeAction::Searching => Some(Icon::Spinner),
            EpisodeAction::Pause => Some(Icon::Pause),
            EpisodeAction::Resume | EpisodeAction::Held => Some(Icon::Download),
            EpisodeAction::Retry => Some(Icon::Sync),
            EpisodeAction::Wait => None,
        }
    }

    /// The ring shows without hovering, whatever the episode.
    fn at_rest(self) -> bool {
        matches!(
            self,
            EpisodeAction::NotAired
                | EpisodeAction::Searching
                | EpisodeAction::Resume
                | EpisodeAction::Held
                | EpisodeAction::Retry
        )
    }

    /// The picture is dimmed: there is no file to play.
    pub fn dims(self) -> bool {
        self.at_rest() || matches!(self, EpisodeAction::Pause | EpisodeAction::Wait)
    }
}

/// How much of an episode is there that plays while the rest comes in: the ring around its button.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loading {
    /// 0..1.
    pub share: f32,
    pub paused: bool,
}

/// The share `done` of a circle of `size` px, clockwise from the top.
fn progress_ring(done: f32, size: f32, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |at, _, window, _| {
            let r = (size - LOADING_RING) / 2.0;
            let c = at.center();
            let on = |turn: f32| {
                let (sin, cos) = (turn * std::f32::consts::TAU).sin_cos();
                point(c.x + px(r * sin), c.y - px(r * cos))
            };
            let done = done.clamp(0.0, 1.0);
            if done <= 0.0 {
                return;
            }
            let mut path = PathBuilder::stroke(px(LOADING_RING));
            path.move_to(on(0.0));
            // In quarters at most: an arc to where it starts is none at all.
            let steps = (done * 4.0).ceil();
            for i in 1..=steps as u32 {
                let to = on(done * i as f32 / steps);
                path.arc_to(point(px(r), px(r)), px(0.0), false, true, to);
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .absolute()
    .inset_0()
}

/// The round button in the middle of a picture, `size` px. `fill`: how far the pointer is on it,
/// 0..1. `id` tells spinners apart.
fn action_ring(
    theme: &Theme,
    id: impl Into<ElementId>,
    action: EpisodeAction,
    size: f32,
    fill: f32,
) -> Option<Div> {
    let glyph = action.glyph()?;
    let searching = action == EpisodeAction::Searching;
    let fill = if searching || action == EpisodeAction::NotAired {
        0.0
    } else {
        fill
    };
    let white = grey(255);
    let glyph_size = (size * 0.4).round();
    let rest = if action == EpisodeAction::Held {
        theme.warning
    } else {
        white
    };
    let color = blend(rest, theme.on_solid, fill);
    let ring = div()
        .size(px(size))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(blend(grey(0).opacity(0.35), theme.solid, fill));
    Some(if searching {
        ring.child(crate::loader::spinner(id, glyph_size, color))
    } else {
        ring.border_1()
            .border_color(blend(white.opacity(0.55), theme.solid, fill))
            .child(icon(glyph).size(px(glyph_size)).text_color(color))
    })
}

/// The bar along the foot of a picture of `w` x `h`: the filled part is `progress`. It is the
/// bottom border of a rounded box the size of the picture, so it bends with the corners; the
/// filled part is that box cut off at the progress.
pub fn foot_bar(theme: &Theme, w: f32, h: f32, radius: f32, progress: f32) -> Div {
    let edge = |color: Hsla| {
        div()
            .absolute()
            .top_0()
            .left_0()
            .w(px(w))
            .h(px(h))
            .rounded(px(radius))
            .border_b(px(BAR_H))
            .border_color(color)
    };
    crate::clip::layer(radius)
        .child(edge(grey(255).opacity(0.18)))
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .bottom_0()
                .w(px(w * progress.clamp(0.0, 1.0)))
                .overflow_hidden()
                .child(edge(theme.accent)),
        )
}

/// The picture of a card.
#[derive(Clone)]
pub enum EpisodeArt {
    /// An episode still or a frame of the file (#145, #147).
    Still(ImageSource),
    /// The anime's banner, small and pre-blurred, spread over a row of cards: each card shows
    /// the slice of `slice` (0 = left edge, 1 = right edge) of an image `span` cards wide.
    Backdrop {
        image: ImageSource,
        /// Width over height of the image.
        aspect: f32,
        slice: f32,
        span: f32,
    },
    /// Nothing to show (yet): a plain surface.
    Empty,
}

/// What a card shows.
#[derive(Clone)]
pub struct EpisodeCardModel {
    pub number: u32,
    /// The AniZip title, or "Episode N".
    pub title: SharedString,
    /// The air date, or "Airs in 2 days" / "Not aired yet". No runtime, but what is left of an
    /// episode you started.
    pub caption: SharedString,
    pub art: EpisodeArt,
    pub watched: bool,
    /// mpv has it open: the title takes the accent, as an anime's does (LIST-12).
    pub playing: bool,
    pub up_next: bool,
    /// In the list, aired, not watched and no file: dimmed with the ring at rest.
    pub not_downloaded: bool,
    pub action: EpisodeAction,
    /// No ring over the art: there is nothing to press. The art dims as `action` says.
    pub ringless: bool,
    /// It plays while it downloads: how far that is, in the ring.
    pub loading: Option<Loading>,
    /// Bar along the art's foot: 1.0 when watched, the resume share otherwise (#146), or how
    /// far a download that cannot play yet is.
    pub progress: Option<f32>,
    /// Card width in px (a grid column).
    pub width: f32,
    /// Eased hover amount, 0..1 (`seiton_ui::hover`).
    pub hover: f32,
}

/// Parts the app wires up.
#[derive(Default)]
pub struct EpisodeCardSlots {
    /// The sync state icon after the caption (cloud, spinning sync, or the Retry warning).
    pub sync: Option<AnyElement>,
    /// Drawn over the art's frame (the flash after "Go to episode").
    pub overlay: Option<AnyElement>,
    /// A button in the art's top right corner, shown while the card is hovered.
    pub corner: Option<AnyElement>,
    /// The corner shows without hovering.
    pub corner_rests: bool,
}

/// Whether the ring shows without hovering.
pub fn ring_at_rest(m: &EpisodeCardModel) -> bool {
    m.action.at_rest() || m.not_downloaded || m.up_next || m.loading.is_some()
}

/// Black over the art at rest: 50% for episodes without a file to watch, 18% for the next
/// episode, none otherwise. One that comes in is on its way from the first to the second.
pub fn rest_dim(m: &EpisodeCardModel) -> f32 {
    if let Some(l) = m.loading {
        if l.paused { 0.5 } else { 0.3 }
    } else if m.action.dims() || m.not_downloaded {
        0.5
    } else if m.up_next {
        0.18
    } else {
        0.0
    }
}

/// Columns for a grid `width` px wide: as many as fit at [`MIN_CARD_W`], rounded down to one of
/// [`COLUMNS`] so a page of 15 fills whole rows.
pub fn columns_for(width: f32) -> usize {
    let fit = ((width + GAP_X) / (MIN_CARD_W + GAP_X)).floor().max(0.0) as usize;
    COLUMNS
        .iter()
        .rev()
        .copied()
        .find(|&c| c <= fit)
        .unwrap_or(COLUMNS[0])
}

/// Card width for `columns` in a grid `width` px wide.
pub fn card_width(width: f32, columns: usize) -> f32 {
    let c = columns.max(1) as f32;
    ((width - GAP_X * (c - 1.0)) / c).max(1.0)
}

/// The backdrop image's box inside a card's art (`w` x `h`): left, top, width and height. The
/// image covers `span` cards side by side (and at least the art's height), and the card shows
/// its `slice`; `zoom` grows it around the art's centre.
pub fn backdrop_rect(w: f32, h: f32, aspect: f32, slice: f32, span: f32, zoom: f32) -> [f32; 4] {
    let aspect = aspect.max(0.01);
    let iw = (w * span.max(1.0)).max(h * aspect);
    let ih = iw / aspect;
    let left = -(iw - w) * slice.clamp(0.0, 1.0);
    let top = -(ih - h) / 2.0;
    // Grow around the art's centre.
    let (cx, cy) = (w / 2.0, h / 2.0);
    let k = 1.0 + zoom;
    [cx + (left - cx) * k, cy + (top - cy) * k, iw * k, ih * k]
}

/// The card. The caller gives it an id, the click and hover listeners and the tooltip.
pub fn episode_card(theme: &Theme, m: &EpisodeCardModel, slots: EpisodeCardSlots) -> Div {
    let w = m.width;
    let h = w * ART_ASPECT;
    let t = m.hover.clamp(0.0, 1.0);
    let not_aired = m.action == EpisodeAction::NotAired;
    let zoom = if not_aired { 0.0 } else { ZOOM * t };

    // Every layer over the art is rounded itself (see `clip`).
    let layer = || crate::clip::layer(ART_RADIUS);
    let picture = art_picture(theme, &m.art, w, zoom, false);

    let at_rest = ring_at_rest(m);
    let rest = rest_dim(m);
    let dim = if not_aired || m.up_next {
        rest
    } else {
        rest + (0.5 - rest) * t
    };
    let ring_opacity = if at_rest { 1.0 } else { t };
    let ring = (!m.ringless)
        .then(|| {
            let id = ("episode-ring", m.number as usize);
            action_ring(theme, id, m.action, RING, t)
        })
        .flatten();
    let ring = ring.map(|ring| match m.loading {
        Some(l) => ring
            .relative()
            .border_color(grey(255).opacity(0.0))
            .child(progress_ring(1.0, RING, grey(255).opacity(0.3)))
            .child(progress_ring(l.share, RING, theme.accent)),
        None => ring,
    });
    let ring = layer()
        .flex()
        .items_center()
        .justify_center()
        .bg(grey(0).opacity(dim))
        .children(ring.map(|ring| ring.opacity(ring_opacity)));

    let badge = div()
        .absolute()
        .top(px(7.0))
        .left(px(7.0))
        .child(number_badge(m.number, m.watched.then_some(Icon::Check)));
    let bar = m
        .progress
        .filter(|p| *p > 0.0 || m.action.dims())
        .map(|p| foot_bar(theme, w, h, ART_RADIUS, p));
    let corner = slots.corner.map(|el| {
        div()
            .absolute()
            .top(px(7.0))
            .right(px(7.0))
            .opacity(if slots.corner_rests { 1.0 } else { t })
            .child(el)
    });

    let art = div()
        .relative()
        .w(px(w))
        .h(px(h))
        .rounded(px(ART_RADIUS))
        .overflow_hidden()
        .bg(theme.surface_raised)
        .child(picture)
        // Keeps the badges readable on any picture.
        .child(layer().bg(linear_gradient(
            180.0,
            linear_color_stop(grey(0).opacity(0.0), 0.55),
            linear_color_stop(grey(0).opacity(0.6), 1.0),
        )))
        .child(ring)
        .child(badge)
        .children(bar)
        .children(corner)
        .child(layer().border_1().border_color(theme.border));
    // The outline of the next episode sits 2 px outside the art, so it is not clipped.
    let frame = div()
        .relative()
        .child(art)
        .when(m.up_next, |el| {
            el.child(
                div()
                    .absolute()
                    .top(px(-4.0))
                    .left(px(-4.0))
                    .right(px(-4.0))
                    .bottom(px(-4.0))
                    .rounded(px(ART_RADIUS + 4.0))
                    .border_2()
                    .border_color(theme.accent),
            )
        })
        .children(slots.overlay);

    // The meta line follows the title directly: one-line titles leave no gap above it.
    let text = div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .text_size(ui_size(layout::TEXT_BODY))
                .font_weight(gpui::FontWeight::MEDIUM)
                .line_height(ui_size(17.0))
                .max_h(ui_size(34.0))
                .overflow_hidden()
                .line_clamp(2)
                .text_ellipsis()
                .text_color(if m.playing {
                    theme.accent
                } else if m.watched {
                    theme.text_muted
                } else {
                    theme.text
                })
                .child(m.title.clone()),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout::SPACE_XS_SM))
                .min_h(px(16.0))
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_faint)
                .child(div().truncate().child(m.caption.clone()))
                .children(slots.sync),
        );
    div()
        .w(px(w))
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .cursor_pointer()
        .when(not_aired, |el| el.opacity(0.5))
        .child(frame)
        .child(text)
}

/// The picture of a card `w` px wide, grown by `zoom` around its centre, or in greys.
fn art_picture(theme: &Theme, art: &EpisodeArt, w: f32, zoom: f32, greys: bool) -> Div {
    let h = w * ART_ASPECT;
    let layer = || crate::clip::layer(ART_RADIUS);
    match art {
        EpisodeArt::Still(source) => {
            // A still is the backdrop of a single card: covered and centred.
            let aspect = match source {
                ImageSource::Render(data) => {
                    let s = data.size(0);
                    s.width.0 as f32 / s.height.0.max(1) as f32
                }
                _ => 1.0 / ART_ASPECT,
            };
            art_image(
                source,
                backdrop_rect(w, h, aspect, 0.5, 1.0, zoom),
                ObjectFit::Cover,
                greys,
            )
        }
        EpisodeArt::Backdrop {
            image,
            aspect,
            slice,
            span,
        } => {
            let rect = backdrop_rect(w, h, *aspect, *slice, *span, zoom);
            art_image(image, rect, ObjectFit::Fill, greys)
                // A backdrop, not a still: about 60% brightness.
                .child(layer().bg(grey(0).opacity(0.4)))
        }
        EpisodeArt::Empty => layer().bg(theme.surface_raised),
    }
}

/// What the mark before the words on a [`carousel_card`] says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardMark {
    Watched,
    Playing,
}

/// One card of the carousel on Now Playing (NP-01): an episode, or an anime to choose.
pub struct CarouselCardModel {
    /// On the picture: the number, or a name. Empty: nothing.
    pub tag: SharedString,
    pub mark: Option<CardMark>,
    pub art: EpisodeArt,
    pub width: f32,
    /// Its size next to the one in the middle; the tag shrinks with it.
    pub scale: f32,
    /// How much it is the one in the middle, 0..1: its shadow.
    pub near: f32,
    /// Not in the library: in greys.
    pub missing: bool,
    /// The tag is in the right corner, the one nearest to the middle, and how visible it is
    /// while it changes sides.
    pub tag_right: bool,
    pub tag_opacity: f32,
}

/// The card of [`CarouselCardModel`], to be placed by the caller, who gives it an id and the
/// listeners. `media` takes the place of the picture: the video of the built-in player.
pub fn carousel_card(theme: &Theme, m: &CarouselCardModel, media: Option<AnyElement>) -> Div {
    let layer = || crate::clip::layer(ART_RADIUS);
    let white = grey(255);
    let edge = px(layout::SPACE_MD * m.scale);
    // Whole sizes only: every other one is drawn anew for each step of a move.
    let sized = |v: f32| ui_size((v * m.scale).round());
    let tag = (!m.tag.is_empty()).then(|| {
        let mark = m.mark.map(|mark| match mark {
            // The plate is dark in both themes; the accent of a light one is too.
            CardMark::Watched => {
                icon(Icon::Check).text_color(if theme.is_dark() { theme.accent } else { white })
            }
            CardMark::Playing => icon(Icon::Bars).text_color(white),
        });
        div()
            .absolute()
            .bottom(edge)
            .map(|el| {
                if m.tag_right {
                    el.right(edge)
                } else {
                    el.left(edge)
                }
            })
            .max_w(px(m.width) - 2.0 * edge)
            .h(sized(28.0))
            .px(px(layout::SPACE_SM_MD * m.scale))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_XS_SM * m.scale))
            .rounded(px(layout::RADIUS_LG * m.scale))
            .bg(grey(0).opacity(0.74))
            .opacity(m.tag_opacity)
            .text_size(sized(layout::TEXT_NUMBER))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(white)
            .children(mark.map(|i| i.size(sized(15.0))))
            .child(div().min_w_0().truncate().child(m.tag.clone()))
    });
    let picture = match media {
        Some(el) => el,
        None => art_picture(theme, &m.art, m.width, 0.0, m.missing).into_any_element(),
    };
    div()
        .w(px(m.width))
        .h(px(m.width * ART_ASPECT))
        .rounded(px(ART_RADIUS))
        .bg(theme.surface_raised)
        .when(m.near > 0.0, |el| {
            el.shadow(vec![BoxShadow {
                color: grey(0).opacity(if theme.is_dark() { 0.55 } else { 0.2 } * m.near),
                offset: point(px(0.0), px(18.0 * m.near)),
                blur_radius: px(50.0 * m.near),
                spread_radius: px(0.0),
                inset: false,
            }])
        })
        .child(
            layer()
                .when(m.missing, |el| el.opacity(MISSING))
                .child(picture),
        )
        .child(layer().border_1().border_color(theme.border))
        .children(tag)
}

/// The number on the picture of a card, with a mark before it.
fn number_badge(n: u32, mark: Option<Icon>) -> Div {
    let white = grey(255);
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .px(px(6.0))
        .py(px(1.0))
        .rounded(px(layout::RADIUS_SM))
        .text_size(ui_size(layout::TEXT_SMALL))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        // A neutral plate either way: the accent is kept for progress and the up-next outline.
        .bg(grey(0).opacity(0.65))
        .text_color(white)
        .children(mark.map(|m| icon(m).size(px(layout::TEXT_SMALL)).text_color(white)))
        .child(SharedString::from(n.to_string()))
}

/// The art's picture: `rect` (left, top, width, height from [`backdrop_rect`]) is the whole
/// image, which may reach past the art; only the part inside the art is painted, with its
/// rounded corners. Decoded images go through [`ArtImage`]; anything else falls back to a
/// plain `img` with square corners.
fn art_image(source: &ImageSource, rect: [f32; 4], fit: ObjectFit, greys: bool) -> Div {
    let [left, top, w, h] = rect;
    match source {
        ImageSource::Render(data) => div().absolute().inset_0().child(ArtImage {
            data: data.clone(),
            rect,
            greys,
        }),
        _ => div().absolute().inset_0().child(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(w))
                .h(px(h))
                .child(
                    img(source.clone())
                        .size_full()
                        .object_fit(fit)
                        .grayscale(greys),
                ),
        ),
    }
}

/// Paints a decoded image cropped to its element with rounded corners (the zui fork's
/// `paint_image_fitted` crops through the atlas tile, so the zoom never needs a clip).
struct ArtImage {
    data: Arc<RenderImage>,
    rect: [f32; 4],
    greys: bool,
}

impl Element for ArtImage {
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
        let style = gpui::Style {
            size: size(gpui::relative(1.0).into(), gpui::relative(1.0).into()),
            ..Default::default()
        };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _state: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        _cx: &mut App,
    ) {
        let [left, top, w, h] = self.rect;
        let fitted = Bounds {
            origin: point(bounds.origin.x + px(left), bounds.origin.y + px(top)),
            size: size(px(w), px(h)),
        };
        // The crop must stay inside the image.
        let visible = bounds.intersect(&fitted);
        if visible.size.width <= px(0.0) || visible.size.height <= px(0.0) {
            return;
        }
        let radii = Corners::all(px(ART_RADIUS)).clamp_radii_for_quad_size(visible.size);
        let _ = window.paint_image_fitted(visible, fitted, radii, self.data.clone(), 0, self.greys);
    }
}

impl IntoElement for ArtImage {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

/// The ring flashed around a card after "Go to episode": 3 px accent, 2 px outside the art.
/// The caller fades it.
pub fn flash_ring(theme: &Theme) -> Div {
    div()
        .absolute()
        .top(px(-5.0))
        .left(px(-5.0))
        .right(px(-5.0))
        .bottom(px(-5.0))
        .rounded(px(ART_RADIUS + 5.0))
        .border_3()
        .border_color(theme.accent)
}

/// Colour of a sync icon on the meta line.
pub fn sync_color(theme: &Theme, failed: bool) -> Hsla {
    if failed {
        theme.warning
    } else {
        theme.text_muted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(action: EpisodeAction) -> EpisodeCardModel {
        EpisodeCardModel {
            number: 1,
            title: "Episode 1".into(),
            caption: "".into(),
            art: EpisodeArt::Empty,
            watched: false,
            playing: false,
            up_next: false,
            not_downloaded: false,
            action,
            ringless: false,
            loading: None,
            progress: None,
            width: 200.0,
            hover: 0.0,
        }
    }

    #[test]
    fn the_ring_rests_only_where_it_tells_something() {
        let mut c = card(EpisodeAction::Play);
        assert!(!ring_at_rest(&c));
        assert_eq!(rest_dim(&c), 0.0);
        c.up_next = true;
        assert!(ring_at_rest(&c));
        assert_eq!(rest_dim(&c), 0.18);
        let mut c = card(EpisodeAction::Download);
        // Watched and deleted: the ⤓ ring only on hover.
        assert!(!ring_at_rest(&c));
        c.not_downloaded = true;
        assert!(ring_at_rest(&c));
        assert_eq!(rest_dim(&c), 0.5);
        c.up_next = true;
        assert_eq!(rest_dim(&c), 0.5);
        let c = card(EpisodeAction::NotAired);
        assert!(ring_at_rest(&c));
        assert_eq!(rest_dim(&c), 0.5);
        // It plays while it comes in: the ring tells how far it is.
        let mut c = card(EpisodeAction::Play);
        c.not_downloaded = true;
        for (paused, dim) in [(false, 0.3), (true, 0.5)] {
            c.loading = Some(Loading { share: 0.4, paused });
            assert!(ring_at_rest(&c));
            assert_eq!(rest_dim(&c), dim);
        }
        // While it downloads the bar tells enough; what waits for the user shows its button.
        for (action, rests) in [
            (EpisodeAction::Pause, false),
            (EpisodeAction::Wait, false),
            (EpisodeAction::Searching, true),
            (EpisodeAction::Resume, true),
            (EpisodeAction::Held, true),
            (EpisodeAction::Retry, true),
        ] {
            let c = card(action);
            assert_eq!(ring_at_rest(&c), rests, "{action:?}");
            assert_eq!(rest_dim(&c), 0.5, "{action:?}");
        }
    }

    #[test]
    fn columns_divide_a_page_into_whole_rows() {
        assert_eq!(columns_for(0.0), 3);
        // 5 x 200 + 4 x 14 = 1056.
        assert_eq!(columns_for(1055.0), 3);
        assert_eq!(columns_for(1056.0), 5);
        // 6 fit, but 6 would leave a short row of 15: 5.
        assert_eq!(columns_for(1500.0), 5);
        assert_eq!(columns_for(5000.0), 5);
        assert!((card_width(1056.0, 5) - 200.0).abs() < 1e-3);
    }

    #[test]
    fn each_column_shows_its_slice_of_the_banner() {
        // A 4.75:1 banner over four 160 x 90 cards: 640 x ~135, centred vertically.
        let (w, h) = (160.0, 90.0);
        let first = backdrop_rect(w, h, 4.75, 0.0, 4.0, 0.0);
        let last = backdrop_rect(w, h, 4.75, 1.0, 4.0, 0.0);
        assert_eq!(first[0], 0.0);
        assert!((first[2] - 640.0).abs() < 1e-3);
        assert!(
            (last[0] + 480.0).abs() < 1e-3,
            "the right edge ends the row"
        );
        assert!(first[1] < 0.0 && (first[1] * 2.0 + first[3] - h).abs() < 1e-3);
        // A portrait cover (the fallback) still covers the art.
        let cover = backdrop_rect(w, h, 0.7, 0.5, 1.0, 0.0);
        assert!(cover[2] >= w && cover[3] >= h);
        // Zoom grows around the centre.
        let z = backdrop_rect(w, h, 4.75, 0.0, 4.0, 0.03);
        assert!(z[0] < 0.0 && z[2] > first[2]);
    }
}
