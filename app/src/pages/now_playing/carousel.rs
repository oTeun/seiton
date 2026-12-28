//! Where the cards of the Now Playing carousel stand and which one it belongs on (NP-01). Pure:
//! the movement itself is the Schedule's `Strip`, with episodes for days.

use seiton_core::AnimeId;
use seiton_ui::episode::ART_ASPECT;

/// Width of the card in the middle, and in a window narrower than [`WIDE`].
const CARD_W: f32 = 440.0;
const SMALL_CARD_W: f32 = 340.0;
const WIDE: f32 = 1100.0;
/// Size of the cards beside it, and how much of them shows.
const SIDE: f32 = 0.76;
const SIDE_OPACITY: f32 = 0.62;
const GAP: f32 = 24.0;
/// The cards fade out over this share of the page at both sides.
const FADE: f32 = 0.14;

/// The carousel in a page `w` wide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Stage {
    pub w: f32,
    /// The window has room for the larger sizes.
    pub wide: bool,
    /// The card in the middle.
    pub card_w: f32,
    pub card_h: f32,
}

/// One card on the stage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    /// Its size next to the one in the middle.
    pub scale: f32,
    pub opacity: f32,
    /// How much it is the one in the middle: 1 there, 0 from half a card away.
    pub near: f32,
    /// The number is in the right corner, and how visible it is while it changes sides.
    pub number_right: bool,
    pub number_opacity: f32,
}

impl Stage {
    pub fn new(w: f32, window_w: f32) -> Self {
        let wide = window_w >= WIDE;
        let card_w = if wide { CARD_W } else { SMALL_CARD_W };
        Self {
            w,
            wide,
            card_w,
            card_h: (card_w * ART_ASPECT).round(),
        }
    }

    pub fn fade(&self) -> f32 {
        self.w * FADE
    }

    /// From the middle to the first card beside it: how far the pointer goes for one episode.
    pub fn step(&self) -> f32 {
        self.card_w * (1.0 + SIDE) / 2.0 + GAP
    }

    /// The same between two cards further on.
    fn far_step(&self) -> f32 {
        self.card_w * SIDE + GAP
    }

    /// Cards further from the middle than this are out of sight.
    pub fn reach(&self) -> f32 {
        let edge = (self.w + self.card_w * SIDE) / 2.0;
        (1.0 + ((edge - self.step()) / self.far_step()).max(0.0)).min(3.0)
    }

    /// The card `d` episodes from the middle.
    pub fn place(&self, d: f32) -> Place {
        let a = d.abs();
        let scale = 1.0 - (1.0 - SIDE) * a.min(1.0);
        let off = a.min(1.0) * self.step() + (a - 1.0).max(0.0) * self.far_step();
        let w = self.card_w * scale;
        Place {
            x: self.w / 2.0 + off.copysign(d) - w / 2.0,
            y: (self.card_h - w * ART_ASPECT) / 2.0,
            w,
            scale,
            // Two at each side, however wide the window.
            opacity: (1.0 - (1.0 - SIDE_OPACITY) * a.min(1.0)) * (3.0 - a).clamp(0.0, 1.0),
            near: (1.0 - 2.0 * a).max(0.0),
            number_right: d < -0.5,
            number_opacity: if d < 0.0 {
                (1.0 - 2.0 * a.min(1.0)).abs()
            } else {
                1.0
            },
        }
    }
}

/// The narrowest width that breaks `name` into two lines, or all of it when that is not possible.
pub(super) fn two_lines(name: &str, width: impl Fn(&str) -> f32) -> f32 {
    name.match_indices(' ')
        .map(|(at, _)| width(&name[..at]).max(width(&name[at + 1..])))
        .fold(width(name), f32::min)
}

/// What the carousel is about: the episode mpv has open, or the one that is over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct About {
    pub n: u32,
    /// The one after it, once it is over.
    pub next: Option<u32>,
    /// The countdown waits for the window to be looked at.
    pub waits: bool,
}

impl About {
    /// The episode in the middle.
    pub fn centre(&self) -> u32 {
        self.next.filter(|_| !self.waits).unwrap_or(self.n)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Go {
    /// The user looks around: leave it where it is.
    Stay,
    Jump,
    Glide,
}

/// Brings the carousel to its episode when that changes, and only then.
#[derive(Default)]
pub(super) struct Centre {
    on: Option<(AnimeId, u32)>,
}

impl Centre {
    /// The page is opened anew.
    pub fn forget(&mut self) {
        self.on = None;
    }

    pub fn follow(&mut self, id: AnimeId, n: u32) -> Go {
        match self.on.replace((id, n)) {
            Some(on) if on == (id, n) => Go::Stay,
            Some((shown, _)) if shown == id => Go::Glide,
            _ => Go::Jump,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_shrink_beside_the_middle_and_never_touch() {
        // The page of a window of 1320, and of the smallest.
        let s = Stage::new(1082.0, 1320.0);
        assert_eq!((s.card_w, s.card_h), (440.0, 248.0));
        assert_eq!(Stage::new(840.0, 900.0).card_w, 340.0);
        let mid = s.place(0.0);
        assert_eq!((mid.x, mid.y.round(), mid.w), (321.0, 0.0, 440.0));
        assert_eq!((mid.near, mid.opacity, mid.scale), (1.0, 1.0, 1.0));
        for d in [-1.0f32, 1.0] {
            let side = s.place(d);
            assert!((side.w - 334.4).abs() < 0.01);
            assert!(side.near == 0.0 && (side.opacity - 0.62).abs() < 0.01);
            assert!(side.x + side.w > s.fade() && side.x < s.w - s.fade());
        }
        // Halfway a move as well.
        for i in -26..26 {
            let (a, b) = (s.place(i as f32 / 10.0), s.place(i as f32 / 10.0 + 1.0));
            assert!(a.x + a.w + GAP * 0.5 <= b.x, "{i}: {a:?} {b:?}");
        }
        // What is left out is out of sight, in a wide window too.
        for w in [840.0, 1100.0, 2328.0, 3400.0] {
            let s = Stage::new(w, w + 238.0);
            let out = s.place(s.reach());
            assert!(out.x >= w - 0.5 || out.opacity == 0.0, "{w}");
        }
        // The number is at the corner nearest to the middle, and gone when it changes sides.
        assert!(s.place(-1.0).number_right && !s.place(1.0).number_right);
        assert!(s.place(-0.5).number_opacity < 0.01);
        assert_eq!(s.place(0.5).number_opacity, 1.0);
    }

    #[test]
    fn a_long_name_breaks_in_the_middle() {
        let width = |s: &str| s.chars().count() as f32;
        assert_eq!(two_lines("Frieren", width), 7.0);
        assert_eq!(two_lines("One Two Three Four", width), 10.0);
        assert_eq!(two_lines("A Verylongword", width), 12.0);
    }

    #[test]
    fn the_middle_is_what_plays_then_the_next_episode() {
        let about = |n, next, waits| About { n, next, waits }.centre();
        assert_eq!(about(7, None, false), 7);
        // Over: the next one, once someone looks.
        assert_eq!(about(7, Some(8), true), 7);
        assert_eq!(about(7, Some(8), false), 8);
        // The last one: it stays.
        assert_eq!(about(12, None, false), 12);
    }

    #[test]
    fn it_only_goes_back_when_the_episode_changes_or_the_page_opens() {
        let (a, b) = (AnimeId(1), AnimeId(2));
        let mut c = Centre::default();
        assert_eq!(c.follow(a, 7), Go::Jump);
        assert_eq!(c.follow(a, 7), Go::Stay);
        assert_eq!(c.follow(a, 8), Go::Glide);
        assert_eq!(c.follow(a, 8), Go::Stay);
        assert_eq!(c.follow(b, 8), Go::Jump);
        c.forget();
        assert_eq!(c.follow(b, 8), Go::Jump);
    }
}
