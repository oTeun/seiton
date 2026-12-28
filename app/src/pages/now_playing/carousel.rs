//! Where the episodes of the Now Playing carousel stand and which one it belongs on (NP-01). Pure:
//! the movement itself is the Schedule's `Strip`, with episodes for days.

use seiton_core::AnimeId;
use seiton_ui::episode::ART_ASPECT;
use seiton_ui::theme::layout;

/// Width of the card in the middle: the picture supports the text around it, not the reverse.
const CARD_W: f32 = 460.0;
/// The most of a narrow page it takes.
const SHARE: f32 = 0.42;
/// Width of the text and the player controls, wider than the card so long names have room.
const TEXT_W: f32 = 640.0;
/// Sizes of the first and the second card beside it.
const SIDE: f32 = 0.76;
const FAR: f32 = 0.66;
const GAP: f32 = 22.0;
/// Room above the card for the anime's name, and below it for the title and the player controls.
const HEAD: f32 = 56.0;
const FOOT: f32 = 172.0;

/// The carousel in a page of a certain size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Stage {
    pub w: f32,
    /// The card in the middle.
    pub card_w: f32,
    pub card_h: f32,
    pub top: f32,
    /// The text above and below it.
    pub text_w: f32,
}

/// One card on the stage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    /// How much it is the one in the middle: 1 there, 0 from half a card away.
    pub near: f32,
    /// Black over it.
    pub dim: f32,
    /// The number is in the right corner, and how visible it is while it changes sides.
    pub number_right: bool,
    pub number_opacity: f32,
    /// The middle of what is in sight of it, from its left edge.
    pub ring_x: f32,
}

impl Stage {
    /// `text`: how much larger than normal the text is.
    pub fn new(w: f32, h: f32, text: f32) -> Self {
        let (head, foot) = (HEAD * text, FOOT * text);
        let by_height = (h - head - foot) / ART_ASPECT;
        let card_w = CARD_W.min(w * SHARE).min(by_height).max(200.0).round();
        let card_h = (card_w * ART_ASPECT).round();
        // The text and the picture together are in the middle, with the room for the player
        // controls also when those are gone: nothing jumps when the episode is over.
        let top = (h - head - card_h - foot) / 2.0 + head;
        Self {
            w,
            card_w,
            card_h,
            top: top.max(head).round(),
            text_w: TEXT_W.min(w - 2.0 * layout::PAGE_GUTTER),
        }
    }

    /// The left edge of the text above and below the card.
    pub fn text_left(&self) -> f32 {
        ((self.w - self.text_w) / 2.0).round()
    }

    /// From the middle to the first card beside it: how far the pointer goes for one episode.
    pub fn step(&self) -> f32 {
        self.card_w * (1.0 + SIDE) / 2.0 + GAP
    }

    /// The same between two cards further on.
    fn far_step(&self) -> f32 {
        self.card_w * (SIDE + FAR) / 2.0 + GAP
    }

    /// Cards further from the middle than this are out of sight.
    pub fn reach(&self) -> f32 {
        let edge = (self.w + self.card_w * SIDE) / 2.0;
        1.0 + ((edge - self.step()) / self.far_step()).max(0.0)
    }

    /// The card `d` episodes from the middle.
    pub fn place(&self, d: f32) -> Place {
        let a = d.abs();
        let (scale, off) = if a <= 1.0 {
            (1.0 - (1.0 - SIDE) * a, a * self.step())
        } else {
            let scale = SIDE - (SIDE - FAR) * (a - 1.0).min(1.0);
            (scale, self.step() + (a - 1.0) * self.far_step())
        };
        let w = self.card_w * scale;
        let x = self.w / 2.0 + off.copysign(d) - w / 2.0;
        let seen = (x.max(0.0), (x + w).min(self.w));
        Place {
            x,
            y: self.top + (self.card_h - w * ART_ASPECT) / 2.0,
            w,
            near: (1.0 - 2.0 * a).max(0.0),
            dim: 0.36 * a.min(1.0),
            number_right: d < -0.5,
            number_opacity: if d < 0.0 {
                (1.0 - 2.0 * a.min(1.0)).abs()
            } else {
                1.0
            },
            ring_x: if seen.0 < seen.1 {
                (seen.0 + seen.1) / 2.0 - x
            } else {
                w / 2.0
            },
        }
    }
}

/// What the carousel is about: the episode mpv has open, or the one that is over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct About {
    pub n: u32,
    /// The one after it, once it is over and the library has it.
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
    fn the_card_in_the_middle_fits_every_window() {
        // 1320 x 880, and the smallest window with the narrow sidebar.
        let big = Stage::new(1088.0, 816.0, 1.0);
        assert_eq!((big.card_w, big.card_h), (457.0, 257.0));
        assert_eq!((big.text_w, big.text_left()), (640.0, 224.0));
        assert_eq!(Stage::new(2328.0, 1376.0, 1.0).card_w, 460.0);
        for (w, h, text) in [
            (840.0, 535.0, 1.0),
            (840.0, 535.0, 1.3),
            (1088.0, 816.0, 1.3),
        ] {
            let s = Stage::new(w, h, text);
            // The text is wider than the picture, and the neighbours show beside it.
            assert!(s.card_w >= 200.0 && s.card_w < s.text_w * 0.75, "{s:?}");
            assert!(s.place(1.0).x + s.card_w * 0.5 < w, "{s:?}");
            let (above, below) = (s.top - HEAD * text, h - s.top - s.card_h - FOOT * text);
            assert!(above >= -0.5 && (above - below).abs() <= 2.0, "{s:?}");
        }
    }

    #[test]
    fn cards_shrink_beside_the_middle_and_never_touch() {
        let s = Stage::new(1100.0, 816.0, 1.0);
        let mid = s.place(0.0);
        assert_eq!((mid.x, mid.w), (320.0, 460.0));
        assert!((mid.y - s.top).abs() < 0.5);
        assert_eq!((mid.near, mid.dim, mid.ring_x), (1.0, 0.0, 230.0));
        for d in [-1.0f32, 1.0] {
            let side = s.place(d);
            assert!((side.w - 349.6).abs() < 0.01);
            assert!(side.near == 0.0 && side.dim > 0.3);
            // The ring is in the part that shows.
            let ring = side.x + side.ring_x;
            assert!(ring > 0.0 && ring < s.w, "{ring}");
        }
        // Halfway a move as well.
        for i in -26..26 {
            let (a, b) = (s.place(i as f32 / 10.0), s.place(i as f32 / 10.0 + 1.0));
            assert!(a.x + a.w + GAP * 0.5 <= b.x, "{i}: {a:?} {b:?}");
        }
        // What is left out is out of sight, in a wide window too.
        for w in [840.0, 1100.0, 2328.0, 3400.0] {
            let s = Stage::new(w, 900.0, 1.0);
            assert!(s.place(s.reach()).x >= w - 0.5, "{w}");
        }
        // The number is at the corner nearest to the middle, and gone when it changes sides.
        assert!(s.place(-1.0).number_right && !s.place(1.0).number_right);
        assert!(s.place(-0.5).number_opacity < 0.01);
        assert_eq!(s.place(0.5).number_opacity, 1.0);
    }

    #[test]
    fn the_middle_is_what_plays_then_the_next_episode() {
        let about = |n, next, waits| About { n, next, waits }.centre();
        assert_eq!(about(7, None, false), 7);
        // Over: the next one, once someone looks.
        assert_eq!(about(7, Some(8), true), 7);
        assert_eq!(about(7, Some(8), false), 8);
        // The last one, or the next is not in the library: it stays.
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
