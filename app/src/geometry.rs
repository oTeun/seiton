//! SHELL-02: main window geometry and maximized state persisted in session.json.
//! A saved position is only reused while enough of it lies on a connected display;
//! otherwise the saved size is centred on the primary display.

use std::time::Duration;

use gpui::{App, Bounds, Context, Pixels, Window, WindowBounds, point, px, size};
use seiton_store::settings::WindowState;
use seiton_ui::theme::layout;

use crate::shell::Shell;

/// How much of the title strip must stay on some display for a saved position to count.
const MIN_VISIBLE: f32 = 120.0;
/// Bounds changes arrive per pixel while dragging; write session.json once they settle.
const SAVE_DELAY: Duration = Duration::from_millis(800);

/// A plain rectangle so the placement rule can be tested without a gpui display.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Where the window opens: the size to use and, when it is still visible, the saved origin.
/// Without a usable origin the window is centred on `primary`, shrunk to fit it so the
/// titlebar is never off screen (`None` only when no display is known).
pub fn place(
    saved: &WindowState,
    displays: &[Rect],
    primary: Option<Rect>,
) -> ((f32, f32), Option<(f32, f32)>) {
    let (min_w, min_h) = layout::WINDOW_MIN_SIZE;
    let (w, h) = if saved.width == 0 || saved.height == 0 {
        layout::WINDOW_SIZE
    } else {
        (
            (saved.width as f32).max(min_w),
            (saved.height as f32).max(min_h),
        )
    };
    let origin = match (saved.x, saved.y) {
        (Some(x), Some(y)) if saved.width > 0 && saved.height > 0 => Some((x as f32, y as f32)),
        _ => None,
    };
    let visible = origin.filter(|&(x, y)| {
        // The top strip (where the titlebar is) must overlap a display by MIN_VISIBLE px
        // horizontally, and its top edge must be on that display, so it can be dragged.
        displays.iter().any(|d| {
            let overlap = (x + w).min(d.x + d.w) - x.max(d.x);
            overlap >= MIN_VISIBLE.min(w) && y >= d.y && y < d.y + d.h - 20.0
        })
    });
    if visible.is_some() {
        return ((w, h), visible);
    }
    match primary {
        Some(d) => {
            let (w, h) = (w.min(d.w), h.min(d.h));
            let x = d.x + ((d.w - w) / 2.0).floor();
            let y = d.y + ((d.h - h) / 2.0).floor();
            ((w, h), Some((x, y)))
        }
        None => ((w, h), None),
    }
}

fn rect(d: &dyn gpui::PlatformDisplay) -> Rect {
    let b = d.bounds();
    Rect {
        x: f32::from(b.origin.x),
        y: f32::from(b.origin.y),
        w: f32::from(b.size.width),
        h: f32::from(b.size.height),
    }
}

/// The window bounds to open with.
pub fn initial_bounds(saved: &WindowState, cx: &App) -> WindowBounds {
    let displays: Vec<Rect> = cx.displays().iter().map(|d| rect(d.as_ref())).collect();
    let primary = cx.primary_display().map(|d| rect(d.as_ref()));
    let ((w, h), origin) = place(saved, &displays, primary);
    let bounds = match origin {
        Some((x, y)) => Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
        None => Bounds::centered(None, size(px(w), px(h)), cx),
    };
    if saved.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    }
}

/// The restore bounds and maximized flag of a live window, or `None` while it is
/// minimized/hidden (Windows then reports the -32000 parking position).
pub(crate) fn capture(window: &Window) -> Option<WindowState> {
    let (bounds, maximized): (Bounds<Pixels>, bool) = match window.window_bounds() {
        WindowBounds::Windowed(b) => (b, false),
        WindowBounds::Maximized(b) | WindowBounds::Fullscreen(b) => (b, true),
    };
    let x = f32::from(bounds.origin.x);
    let y = f32::from(bounds.origin.y);
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    if x <= -30000.0 || y <= -30000.0 || w < 1.0 || h < 1.0 {
        return None;
    }
    Some(WindowState {
        width: w.round() as u32,
        height: h.round() as u32,
        x: Some(x.round() as i32),
        y: Some(y.round() as i32),
        maximized,
    })
}

impl Shell {
    /// Keep `session.window` in step with the window and save it after moves settle.
    pub(crate) fn track_geometry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.observe_window_bounds(window, |this, window, cx| {
            let Some(geometry) = capture(window) else {
                return;
            };
            let changed = this.state.update(cx, |s, _| {
                let changed = s.session.window != geometry;
                s.session.window = geometry;
                changed
            });
            if changed {
                this.geometry_generation += 1;
                let generation = this.geometry_generation;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SAVE_DELAY).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.geometry_generation == generation {
                            this.state.read(cx).save_session();
                        }
                    });
                })
                .detach();
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIMARY: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 1920.0,
        h: 1080.0,
    };
    const LEFT: Rect = Rect {
        x: -1280.0,
        y: 0.0,
        w: 1280.0,
        h: 1024.0,
    };

    fn saved(w: u32, h: u32, x: i32, y: i32) -> WindowState {
        WindowState {
            width: w,
            height: h,
            x: Some(x),
            y: Some(y),
            maximized: false,
        }
    }

    fn place1(saved: &WindowState, displays: &[Rect]) -> ((f32, f32), Option<(f32, f32)>) {
        place(saved, displays, Some(PRIMARY))
    }

    #[test]
    fn first_run_uses_default_size_centred() {
        let (sz, origin) = place1(&WindowState::default(), &[PRIMARY]);
        assert_eq!(sz, layout::WINDOW_SIZE);
        let (w, h) = layout::WINDOW_SIZE;
        assert_eq!(
            origin,
            Some(((1920.0 - w) / 2.0, ((1080.0 - h) / 2.0).floor()))
        );
        // No display information at all: let gpui centre it.
        assert_eq!(place(&WindowState::default(), &[], None).1, None);
    }

    #[test]
    fn a_small_screen_shrinks_the_window_to_fit() {
        let small = Rect {
            x: 0.0,
            y: 0.0,
            w: 819.0,
            h: 614.0,
        };
        let (sz, origin) = place(&WindowState::default(), &[small], Some(small));
        assert_eq!(sz, (819.0, 614.0));
        assert_eq!(origin, Some((0.0, 0.0)));
    }

    #[test]
    fn saved_position_on_a_display_is_kept() {
        let (sz, origin) = place1(&saved(1400, 900, 100, 50), &[PRIMARY]);
        assert_eq!(sz, (1400.0, 900.0));
        assert_eq!(origin, Some((100.0, 50.0)));
        // Also on a secondary display left of the primary one.
        let (_, origin) = place1(&saved(1000, 700, -1200, 10), &[PRIMARY, LEFT]);
        assert_eq!(origin, Some((-1200.0, 10.0)));
    }

    #[test]
    fn position_on_a_disconnected_display_is_centred() {
        let (sz, origin) = place1(&saved(1000, 700, -1200, 10), &[PRIMARY]);
        assert_eq!(sz, (1000.0, 700.0));
        assert_eq!(origin, Some((460.0, 190.0)));
    }

    #[test]
    fn titlebar_above_the_screen_is_rejected() {
        let (_, origin) = place1(&saved(1000, 700, 100, -40), &[PRIMARY]);
        assert_eq!(origin, Some((460.0, 190.0)));
    }

    #[test]
    fn mostly_offscreen_window_is_rejected() {
        let (_, origin) = place1(&saved(1000, 700, 1900, 100), &[PRIMARY]);
        assert_eq!(origin, Some((460.0, 190.0)));
        let (_, origin) = place1(&saved(1000, 700, 1700, 100), &[PRIMARY]);
        assert_eq!(origin, Some((1700.0, 100.0)));
    }

    #[test]
    fn size_is_clamped_to_the_minimum() {
        let (sz, _) = place1(&saved(200, 100, 0, 0), &[PRIMARY]);
        assert_eq!(sz, layout::WINDOW_MIN_SIZE);
    }
}
