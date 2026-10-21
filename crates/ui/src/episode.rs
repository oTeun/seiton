//! One episode card (#144): 16:9 art with the number badge, UP NEXT chip, progress bar and one
//! action ring, then two title lines and a meta line. Data in, element out, like
//! [`crate::anime`]: the app attaches the click rules, the menu, the tooltip, the shake and
//! the sync icon's Retry. No app logic here.

use gpui::{
    AnyElement, Div, Hsla, ImageSource, ObjectFit, ParentElement as _, SharedString, Styled as _,
    StyledImage as _, div, img, linear_color_stop, linear_gradient, prelude::FluentBuilder as _,
    px,
};

use crate::hover::blend;
use crate::icons::{Icon, icon};
use crate::menu::tracked_upper;
use crate::theme::{Theme, grey, layout};
use crate::typography::ui_size;

/// Art height over width.
pub const ART_ASPECT: f32 = 9.0 / 16.0;
/// Narrowest card; the page picks its columns from this.
pub const MIN_CARD_W: f32 = 180.0;
/// Space between columns and between rows of cards.
pub const GAP_X: f32 = 14.0;
pub const GAP_Y: f32 = 18.0;
/// Column counts that divide a page of 24 into whole rows.
pub const COLUMNS: [usize; 4] = [3, 4, 6, 8];
const ART_RADIUS: f32 = 8.0;
const RING: f32 = 46.0;
/// How much the art grows on hover.
const ZOOM: f32 = 0.03;

/// What a click on the card does, shown by the ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EpisodeAction {
    /// The file is in the library: play (or resume) it.
    Play,
    /// Aired without a file: find torrents.
    Download,
    /// Not aired yet: the clock, and a shake.
    NotAired,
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
    /// The air date, or "Airs in 2 days" / "Not aired yet". No runtime.
    pub caption: SharedString,
    pub art: EpisodeArt,
    pub watched: bool,
    pub up_next: bool,
    /// In the list, aired, not watched and no file: dimmed with the ⤓ ring at rest.
    pub not_downloaded: bool,
    pub action: EpisodeAction,
    /// Bar along the art's foot: 1.0 when watched, the resume share otherwise (#146).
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
}

/// Whether the ring shows without hovering.
pub fn ring_at_rest(m: &EpisodeCardModel) -> bool {
    m.action == EpisodeAction::NotAired || m.not_downloaded || m.up_next
}

/// Black over the art at rest: 50% for episodes not aired or not downloaded, 18% for the
/// next episode, none otherwise.
pub fn rest_dim(m: &EpisodeCardModel) -> f32 {
    if m.action == EpisodeAction::NotAired || m.not_downloaded {
        0.5
    } else if m.up_next {
        0.18
    } else {
        0.0
    }
}

/// Columns for a grid `width` px wide: as many as fit at [`MIN_CARD_W`], rounded down to one of
/// [`COLUMNS`] so a page of 24 fills whole rows.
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
    let white = grey(255);

    let picture = match &m.art {
        EpisodeArt::Still(source) => {
            let inset = -(w * zoom / 2.0);
            div()
                .absolute()
                .top(px(inset * ART_ASPECT))
                .left(px(inset))
                .w(px(w * (1.0 + zoom)))
                .h(px(h * (1.0 + zoom)))
                .child(img(source.clone()).size_full().object_fit(ObjectFit::Cover))
        }
        EpisodeArt::Backdrop {
            image,
            aspect,
            slice,
            span,
        } => {
            let [left, top, iw, ih] = backdrop_rect(w, h, *aspect, *slice, *span, zoom);
            div()
                .absolute()
                .top(px(top))
                .left(px(left))
                .w(px(iw))
                .h(px(ih))
                .child(img(image.clone()).size_full().object_fit(ObjectFit::Fill))
                // A backdrop, not a still: about 60% brightness.
                .child(div().absolute().inset_0().bg(grey(0).opacity(0.4)))
        }
        EpisodeArt::Empty => div().absolute().inset_0().bg(theme.surface_raised),
    };

    let at_rest = ring_at_rest(m);
    let rest = rest_dim(m);
    let dim = if not_aired || m.up_next {
        rest
    } else {
        rest + (0.5 - rest) * t
    };
    let ring_opacity = if at_rest { 1.0 } else { t };
    let fill = if not_aired { 0.0 } else { t };
    let ring = div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(grey(0).opacity(dim))
        .child(
            div()
                .size(px(RING))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .border_1()
                .border_color(blend(white.opacity(0.55), theme.solid, fill))
                .bg(blend(grey(0).opacity(0.35), theme.solid, fill))
                .opacity(ring_opacity)
                .child(
                    icon(match m.action {
                        EpisodeAction::Play => Icon::Play,
                        EpisodeAction::Download => Icon::Download,
                        EpisodeAction::NotAired => Icon::History,
                    })
                    .size(px(18.0))
                    .text_color(blend(white, theme.on_solid, fill)),
                ),
        );

    let badge = div()
        .absolute()
        .top(px(7.0))
        .left(px(7.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .px(px(6.0))
        .py(px(1.0))
        .rounded(px(5.0))
        .text_size(ui_size(layout::TEXT_SMALL))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .map(|el| {
            if m.watched {
                el.bg(theme.accent_strong)
                    .text_color(theme.on_accent)
                    .child(icon(Icon::Check).size(px(11.0)).text_color(theme.on_accent))
            } else {
                el.bg(grey(0).opacity(0.65)).text_color(white)
            }
        })
        .child(SharedString::from(m.number.to_string()));
    let up_next = m.up_next.then(|| {
        div()
            .absolute()
            .top(px(7.0))
            .right(px(7.0))
            .px(px(6.0))
            .py(px(2.0))
            .rounded(px(5.0))
            .bg(theme.accent_strong)
            .text_color(theme.on_accent)
            .text_size(ui_size(layout::TEXT_TINY))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child(SharedString::from(tracked_upper("Up next")))
    });
    let bar = m.progress.filter(|p| *p > 0.0).map(|p| {
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(px(3.0))
            .bg(grey(255).opacity(0.18))
            .child(
                div()
                    .h_full()
                    .w(gpui::relative(p.min(1.0)))
                    .bg(theme.accent),
            )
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
        .child(div().absolute().inset_0().bg(linear_gradient(
            180.0,
            linear_color_stop(grey(0).opacity(0.0), 0.55),
            linear_color_stop(grey(0).opacity(0.6), 1.0),
        )))
        .child(ring)
        .child(badge)
        .children(up_next)
        .children(bar)
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(ART_RADIUS))
                .border_1()
                .border_color(theme.border),
        );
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

    div()
        .w(px(w))
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .cursor_pointer()
        .when(not_aired, |el| el.opacity(0.5))
        .child(frame)
        .child(
            div()
                .text_size(ui_size(layout::TEXT_BODY))
                .font_weight(gpui::FontWeight::MEDIUM)
                .line_height(ui_size(17.0))
                // Two lines, always, so the meta lines of a row line up.
                .h(ui_size(34.0))
                .overflow_hidden()
                .line_clamp(2)
                .text_ellipsis()
                .text_color(if m.watched {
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
                .gap(px(6.0))
                .min_h(px(16.0))
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_faint)
                .child(div().truncate().child(m.caption.clone()))
                .children(slots.sync),
        )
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
            up_next: false,
            not_downloaded: false,
            action,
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
    }

    #[test]
    fn columns_divide_a_page_into_whole_rows() {
        assert_eq!(columns_for(0.0), 3);
        assert_eq!(columns_for(400.0), 3);
        // 4 x 180 + 3 x 14 = 762.
        assert_eq!(columns_for(761.0), 3);
        assert_eq!(columns_for(762.0), 4);
        // 5 fit, but 5 would leave a short row: 4.
        assert_eq!(columns_for(960.0), 4);
        assert_eq!(columns_for(1200.0), 6);
        // 8 x 180 + 7 x 14 = 1538.
        assert_eq!(columns_for(1537.0), 6);
        assert_eq!(columns_for(1538.0), 8);
        assert_eq!(columns_for(5000.0), 8);
        assert!((card_width(762.0, 4) - 180.0).abs() < 1e-3);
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
