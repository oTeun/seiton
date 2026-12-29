//! The bar and the row of buttons of the Now Playing page (NP-01, NP-05), shared identically
//! between the docked episode carousel and the expanded theater view (#408, #409, #416, #417).

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, BoxShadow, Context, Div, ElementId, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit,
    ParentElement as _, Pixels, Point, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Window, div, img, point, prelude::FluentBuilder as _, px, relative,
};
use seiton_core::{AnimeId, ListStatus};
use seiton_player::Chapter;
use seiton_ui::button::{btn_ghost, icon_button, icon_button_sized};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::episode::EpisodeAction;
use seiton_ui::focus;
use seiton_ui::frost::frosted;
use seiton_ui::hover::wash_layer;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::loader::spinner;
use seiton_ui::menu::{float, menu_list, popover_card, score_trigger, select_row};
use seiton_ui::score::{score_field, score_text};
use seiton_ui::theme::{Theme, grey, ink, layout, wash, wash_level};
use seiton_ui::typography::{tabular, ui_size};
use seiton_ui::video::video_view;

use super::watched::{Bar, Watched, percent};
use super::{
    COLUMN_W, Episode, MediaKey, NowPlayingEvent, NowPlayingPage, Playing, SequelCard, Show,
};
use crate::episode_downloads::{EpisodeClick, EpisodeDownload, EpisodeOffer};
use crate::nowbar::{bar, thumb, thumb_radius};
use crate::pages::slider::{drag_tracker, fraction};
use crate::player_runtime::PendingStep;

/// Height of the bar's row, all of which seeks.
pub(super) const BAR_ROW: f32 = 28.0;
/// Thickness of the bar, and how much of its track shows.
const TRACK: f32 = 8.0;
const TRACK_INK: f32 = 0.16;
/// Diameter of the playback bar's seek knob.
const SEEK_KNOB: f32 = 16.0;
/// Width of the piece of the bar where the episode is marked.
const MARK: f32 = 6.0;
/// Step for the back/forward skip buttons, in seconds.
pub(super) const SEEK_STEP_SECS: f64 = 10.0;
/// Maximum time to hold an optimistic seek target if mpv does not answer.
const PENDING_SEEK_TIMEOUT: Duration = Duration::from_secs(2);
/// The buttons and their icons; the round one in the middle is the largest.
const SIDE: f32 = 44.0;
const SIDE_ICON: f32 = 22.0;
/// The smaller buttons at both sides: volume, subtitles, full screen.
const UTIL: f32 = 34.0;
const UTIL_ICON: f32 = 18.0;
/// Width of the inline volume slider track.
const VOL_W: f32 = 48.0;
const VOL_TRACK_H: f32 = 4.0;
const VOL_KNOB: f32 = 10.0;
const ROUND: f32 = 56.0;
const ROUND_ICON: f32 = 26.0;
/// Width of the picture of the episode that plays, at the left of the buttons.
/// Score dropdown width (wide enough for "No score" and chevron, matching `AnimePage`).
const SCORE_W: f32 = 118.0;
/// Vertical offset for floating seek-preview pill above the bar.
const PILL_TOP: f32 = -26.0;
/// Vertical offset for floating Skip / Too-slow overlay above the bar.
const ABOVE_BAR_BOTTOM: f32 = BAR_ROW + layout::SPACE_SM;

/// Target time for a relative step (`+10 s` / `-10 s`), clamped to `0..=duration`.
fn seek_step(current: f64, delta: f64, duration: f64) -> f64 {
    (current + delta).clamp(0.0, duration.max(0.0))
}

/// Estimated pixel width of a hover/drag timestamp pill so chapter titles stay centred.
fn preview_pill_width(label: &str) -> f32 {
    let chars = label.chars().count();
    if chars <= 5 {
        46.0
    } else if chars <= 7 {
        58.0
    } else {
        (chars as f32 * 7.2 + 18.0).clamp(58.0, 220.0)
    }
}

/// Left offset of the floating time/chapter pill above the seek knob, clamped inside the bar.
fn drag_pill_left(ratio: f32, bar_w: f32, pill_w: f32) -> f32 {
    if bar_w <= 0.0 {
        return 0.0;
    }
    let center = ratio.clamp(0.0, 1.0) * bar_w;
    (center - pill_w / 2.0).clamp(0.0, (bar_w - pill_w).max(0.0))
}

/// Chapter title at `secs`, if any.
pub(super) fn chapter_at(chapters: &[Chapter], secs: f64) -> Option<&str> {
    chapters
        .iter()
        .rev()
        .find(|c| c.time <= secs + 0.05)
        .map(|c| c.title.as_str())
        .filter(|s| !s.is_empty())
}

/// Active drag on the playback seek bar.
#[derive(Clone, Debug)]
pub(super) struct SeekDrag {
    media: MediaKey,
    secs: f64,
    duration: f64,
}

/// Active pointer hover on the playback seek bar.
#[derive(Clone, Debug)]
pub(super) struct SeekHover {
    pub ratio: f32,
    pub secs: f64,
}

/// Last seek sent to mpv, held until mpv catches up so the bar does not snap back.
#[derive(Clone, Debug)]
pub(super) struct PendingSeek {
    media: MediaKey,
    from: f64,
    target: f64,
    sent_at: Instant,
}

impl PendingSeek {
    fn active(&self, media: &MediaKey, current: Option<(f64, f64)>, now: Instant) -> Option<f64> {
        if &self.media != media {
            return None;
        }
        let (pos, _) = current?;
        let jump = (self.target - self.from).abs();
        if jump <= 0.05 || now.duration_since(self.sent_at) >= PENDING_SEEK_TIMEOUT {
            return None;
        }
        let dist = (pos - self.target).abs();
        let settled = if jump > 2.5 {
            dist <= 2.0
        } else {
            dist <= 0.5 && (pos - self.from).abs() > 0.05
        };
        if settled { None } else { Some(self.target) }
    }
}

/// `m:ss`, or `h:mm:ss` from an hour.
pub(super) fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// What the round button does with an episode that does not play: its icon, its name and whether
/// it can.
fn round(offer: &EpisodeOffer) -> (Icon, &'static str, bool) {
    let can = offer.click != EpisodeClick::Nothing;
    if offer.loading.is_none() && offer.download.as_ref().is_some_and(EpisodeDownload::stops) {
        return (Icon::StopFilled, "Cancel download", true);
    }
    match offer.action {
        EpisodeAction::Play => (Icon::PlayFilled, "Play", can),
        EpisodeAction::NotAired => (Icon::History, "Not aired yet", false),
        EpisodeAction::Searching => (Icon::Spinner, "Searching", false),
        EpisodeAction::Retry => (Icon::Sync, "Retry", can),
        EpisodeAction::Download
        | EpisodeAction::Pause
        | EpisodeAction::Resume
        | EpisodeAction::Held
        | EpisodeAction::Wait => (Icon::Download, "Download", can),
    }
}

/// A large button with a word: `line` around it, `mark` for its icon.
fn word_button(theme: &Theme, glyph: Icon, line: Hsla, mark: Hsla) -> Div {
    focus::control(div(), theme)
        .h(px(SIDE))
        .pl(px(layout::SPACE_MD))
        .pr(px(layout::SPACE_LG))
        .flex()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(layout::SPACE_SM_MD))
        .rounded(px(layout::CONTROL_RADIUS))
        .border_1()
        .border_color(line)
        .whitespace_nowrap()
        .text_size(ui_size(layout::TEXT_TITLE))
        .font_weight(FontWeight::MEDIUM)
        .child(icon(glyph).size(px(18.0)).text_color(mark))
        .cursor_pointer()
        .hover(|s| s.bg(wash(wash_level::HOVER)))
}

/// The same at the size of the other buttons, for the top right corner.
fn corner_button(theme: &Theme, glyph: Icon, line: Hsla, mark: Hsla) -> Div {
    word_button(theme, glyph, line, mark)
        .h(ui_size(layout::CONTROL_H))
        .pl(px(layout::SPACE_SM_MD))
        .pr(px(layout::SPACE_MD))
        .gap(px(layout::SPACE_XS_SM))
        .text_size(ui_size(layout::TEXT_BODY))
}

impl NowPlayingPage {
    /// Another file is open, or mpv got to where it was sent.
    pub(super) fn forget_old_seeks(&mut self, p: &Playing) {
        self.seek_drag.take_if(|d| d.media != p.media);
        self.pending_seek
            .take_if(|s| s.active(&p.media, p.position, Instant::now()).is_none());
    }

    // ---- the bar ---------------------------------------------------------------------------

    /// Words, the bar and a number, always in the same place, with optional Skip / Too-slow
    /// overlays anchored directly above it without changing the column height.
    pub(super) fn np_bar(
        &self,
        theme: &Theme,
        p: &Playing,
        bar: &Bar,
        mark: Option<u8>,
        cx: &mut Context<Self>,
    ) -> Div {
        let row = div()
            .h(ui_size(BAR_ROW))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_LG))
            .text_size(ui_size(layout::TEXT_TITLE))
            .font_features(tabular());
        let left = || div().flex_none().font_weight(FontWeight::MEDIUM);
        let words = || left().text_size(ui_size(layout::TEXT_SECTION));
        let right = |text: String| {
            div()
                .flex_none()
                .min_w(ui_size(layout::SPACE_3XL))
                .text_right()
                .text_color(theme.text_muted)
                .child(text)
        };
        let bar_row = match bar {
            Bar::Playback(at, of) => {
                let shown = self.shown_position(p, *at);
                row.child(left().min_w(ui_size(layout::SPACE_3XL)).child(clock(shown)))
                    .child(self.np_seek_bar(theme, shown, *of, mark, cx))
                    .child(right(clock(*of)))
            }
            Bar::Starts(secs, done) => row
                // Room for two digits, so the bar stays where it is.
                .child(
                    words()
                        .min_w(ui_size(104.0))
                        .child(format!("Starts in {secs}")),
                )
                .child(div().flex_1().child(track(theme.accent, Some(*done)))),
            Bar::Download { text, done } => {
                let change = self.buffering_change_button(theme, p, cx);
                row.child(words().child(text.clone()))
                    .child(div().flex_1().child(track(theme.accent, *done)))
                    .children(done.map(|done| right(percent(done))))
                    .children(change)
            }
            Bar::Empty => row,
        };
        let above = self.np_above_bar(theme, p, cx);
        div().relative().w_full().child(bar_row).children(above)
    }

    /// Optional "Change" button beside the download/buffering bar when waiting on a stream.
    fn buffering_change_button(
        &self,
        theme: &Theme,
        p: &Playing,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let waiting = p.buffering && {
            let b = &self.state.read(cx).builtin;
            // Before a release is found there is none to change; the round button picks one.
            let pending = b.pending_stream.map(|p| p.step == PendingStep::Connecting);
            b.surface.frame().is_none() && pending.unwrap_or(b.stream.is_some())
        };
        if !waiting {
            return None;
        }
        Some(
            btn_ghost(theme, "Change")
                .id("np-buffer-change")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |s, cx| s.stream_try_another_release(cx));
                }))
                .into_any_element(),
        )
    }

    /// Directly above the bar: "Too slow to play" (#401) at the left, and in full screen the word
    /// that skips the opening or the ending (#416) at the right.
    fn np_above_bar(
        &self,
        theme: &Theme,
        p: &Playing,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.tracks_open || self.score_open {
            return None;
        }
        let b = &self.state.read(cx).builtin;
        let full = b.theater;
        let too_slow = (p.live || p.buffering)
            && b.active
            && b.stream.as_ref().is_some_and(|st| st.too_slow.is_some());
        let skip = (b.active && p.live && full)
            .then(|| {
                let (at, of) = p.position?;
                let at = self.shown_position(p, at);
                if let Some(seg) = seiton_player::active_skip(&b.chapters, at, of) {
                    return Some((seg.kind.button_label().to_string(), seg.end));
                }
                let to = seiton_player::skip_ahead(&b.chapters, at, of)?;
                Some((format!("Skip {} s", seiton_player::SKIP_AHEAD_SECS), to))
            })
            .flatten();
        if !too_slow && skip.is_none() {
            return None;
        }
        let slow_pill = too_slow.then(|| {
            let card = div()
                .h(px(SIDE))
                .pl(px(layout::SPACE_MD))
                .pr(px(layout::SPACE_SM))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout::SPACE_SM))
                .rounded(px(layout::CONTROL_RADIUS))
                .border_1()
                .border_color(theme.warning)
                .bg(theme.float_bg())
                .text_size(ui_size(layout::TEXT_BODY))
                .child(icon(Icon::Warning).size(px(16.0)).text_color(theme.warning))
                .child(div().text_color(theme.text).child("Too slow to play"))
                .child(
                    btn_ghost(theme, "Try another")
                        .id("np-too-slow-change")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state
                                .update(cx, |s, cx| s.stream_try_another_release(cx));
                        })),
                );
            frosted(layout::CONTROL_RADIUS, card)
        });
        let skip = skip.map(|(label, to)| self.np_skip(theme, label, to, cx));
        // Docked, it sits in the lower corner of the card instead of across its edge.
        let (inset, bottom) = if full {
            (0.0, px(ABOVE_BAR_BOTTOM))
        } else {
            let row =
                (f32::from(self.page.get().size.width) - 2.0 * layout::SPACE_XL).min(COLUMN_W);
            let card = f32::from(self.center_card_bounds.get().size.width);
            (
                ((row - card) / 2.0 + layout::SPACE_MD).max(0.0),
                self.card_above + px(layout::SPACE_MD),
            )
        };
        Some(
            div()
                .absolute()
                .left(px(inset))
                .right(px(inset))
                .bottom(bottom)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(layout::SPACE_MD))
                .child(div().flex().flex_row().children(slow_pill))
                .child(div().flex().flex_row().children(skip))
                .into_any_element(),
        )
    }

    /// The word that skips to `to`. It has no box; a soft shadow keeps it readable on any picture.
    fn np_skip(&self, theme: &Theme, label: String, to: f64, cx: &mut Context<Self>) -> AnyElement {
        let shade = div()
            .absolute()
            .inset_0()
            .m(px(layout::SPACE_SM))
            .rounded_full()
            .shadow(vec![BoxShadow {
                color: grey(0).opacity(0.6),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(layout::SPACE_LG),
                spread_radius: px(layout::SPACE_XS),
                inset: false,
            }]);
        focus::control(div(), theme)
            .id("np-skip-segment")
            .relative()
            .h(px(UTIL))
            .pl(px(layout::SPACE_MD))
            .cursor_pointer()
            .text_size(ui_size(layout::TEXT_TITLE))
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .opacity(0.85)
            .hover(|s| s.opacity(1.0))
            .child(shade)
            .child(
                div()
                    .relative()
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(layout::SPACE_XS_SM))
                    .text_color(theme.text)
                    .child(label)
                    .child(icon(Icon::SkipNext).size(px(18.0)).text_color(theme.text)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let (media, from) = {
                    let now = &this.state.read(cx).now;
                    (now.media.clone(), now.position.map_or(0.0, |(at, _)| at))
                };
                this.commit_seek(media, from, to, cx);
                this.bump_activity(cx);
                cx.notify();
            }))
            .into_any_element()
    }

    /// Where the bar stands: under the pointer, or where mpv was sent, before mpv says so.
    fn shown_position(&self, p: &Playing, at: f64) -> f64 {
        let pending = || {
            let seek = self.pending_seek.as_ref()?;
            seek.active(&p.media, p.position, Instant::now())
        };
        let drag = self.seek_drag.as_ref().map(|drag| drag.secs);
        drag.or_else(pending).unwrap_or(at)
    }

    /// Interactive playback bar: taller hit area, hover knob, hover/drag time + chapter preview,
    /// chapter notches, downloaded stream segments, and the piece where the episode is marked
    /// (NP-09, #408, #412).
    fn np_seek_bar(
        &self,
        theme: &Theme,
        at: f64,
        of: f64,
        mark: Option<u8>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let dragging = self.seek_drag.is_some();
        let ratio = (at / of).clamp(0.0, 1.0) as f32;
        let (segments, chapters): (Vec<(f32, f32)>, Vec<Chapter>) = {
            let s = self.state.read(cx);
            let segs = s
                .builtin
                .stream
                .as_ref()
                .map(|st| st.stats.segments.clone())
                .unwrap_or_default();
            let chaps = if s.builtin.active {
                s.builtin.chapters.clone()
            } else {
                Vec::new()
            };
            (segs, chaps)
        };
        let mark = mark.map(|percent| {
            div()
                .absolute()
                .top(px((BAR_ROW - TRACK) / 2.0))
                .left(relative(f32::from(percent) / 100.0))
                .ml(px(-MARK / 2.0))
                .w(px(MARK))
                .h(px(TRACK))
                .bg(theme.accent)
        });
        let knob = knob(theme, ratio, SEEK_KNOB, BAR_ROW)
            .opacity(if dragging { 1.0 } else { 0.0 })
            .group_hover("np-seek", |s| s.opacity(1.0));
        let preview = if dragging {
            Some((ratio, at))
        } else {
            self.seek_hover.as_ref().map(|h| (h.ratio, h.secs))
        };
        let pill = preview.map(|(pill_ratio, pill_secs)| {
            let label = match chapter_at(&chapters, pill_secs) {
                Some(ch) => format!("{} \u{b7} {ch}", clock(pill_secs)),
                None => clock(pill_secs),
            };
            let bar_w = self
                .seek_slot
                .get()
                .map_or(0.0, |b| f32::from(b.size.width));
            let pill_w = preview_pill_width(&label);
            div()
                .absolute()
                .top(px(PILL_TOP))
                .left(px(drag_pill_left(pill_ratio, bar_w, pill_w)))
                .px(px(layout::SPACE_XS_SM))
                .py(px(layout::SPACE_2XS))
                .rounded(px(layout::CONTROL_RADIUS))
                .border_1()
                .border_color(theme.border_strong)
                .bg(theme.surface_raised)
                .shadow_md()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text)
                .whitespace_nowrap()
                .child(label)
        });
        div()
            .id("np-seek-bar")
            .group("np-seek")
            .relative()
            .flex_1()
            .h(px(BAR_ROW))
            .flex()
            .items_center()
            .cursor_pointer()
            .child(track_with_segments(
                theme.solid,
                theme.bg,
                Some(ratio),
                &segments,
                &chapters,
                of,
            ))
            .child(drag_tracker(
                self.seek_slot.clone(),
                dragging,
                cx.entity().downgrade(),
                NowPlayingPage::seek_moved,
            ))
            .children(mark)
            .child(knob)
            .children(pill)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered && this.seek_hover.is_some() {
                    this.seek_hover = None;
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if this.seek_drag.is_some() {
                    return;
                }
                let Some(bounds) = this.seek_slot.get() else {
                    return;
                };
                if of <= 0.0 {
                    return;
                }
                let r = fraction(ev.position.x, bounds, 0.0);
                this.seek_hover = Some(SeekHover {
                    ratio: r,
                    secs: f64::from(r) * of,
                });
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    let (media, cur) = {
                        let s = this.state.read(cx);
                        (s.now.media.clone(), s.now.position)
                    };
                    let Some((cur_t, cur_d)) = cur.filter(|(_, d)| *d > 0.0) else {
                        return;
                    };
                    this.seek_drag = Some(SeekDrag {
                        media,
                        secs: cur_t,
                        duration: cur_d,
                    });
                    this.bump_activity(cx);
                    this.seek_moved(ev.position, false, window, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseUpEvent, window, cx| {
                    this.seek_moved(ev.position, true, window, cx);
                }),
            )
    }

    /// Follows the pointer while dragging the playback bar; commits one seek on release.
    fn seek_moved(
        &mut self,
        at: Point<Pixels>,
        done: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if done {
            let Some(drag) = self.seek_drag.take() else {
                return;
            };
            let from = self
                .state
                .read(cx)
                .now
                .position
                .map_or(drag.secs, |(t, _)| t);
            self.commit_seek(drag.media, from, drag.secs, cx);
            cx.notify();
            return;
        }
        let (Some(bounds), Some(drag)) = (self.seek_slot.get(), self.seek_drag.as_mut()) else {
            self.seek_drag = None;
            return;
        };
        let ratio = fraction(at.x, bounds, 0.0);
        drag.secs = f64::from(ratio) * drag.duration;
        cx.notify();
    }

    pub(super) fn step_seek(&mut self, delta: f64, cx: &mut Context<Self>) {
        let (media, pos) = {
            let s = self.state.read(cx);
            (s.now.media.clone(), s.now.position)
        };
        let Some((t, d)) = pos.filter(|(_, d)| *d > 0.0) else {
            return;
        };
        let base = self
            .pending_seek
            .as_ref()
            .and_then(|s| s.active(&media, Some((t, d)), Instant::now()))
            .unwrap_or(t);
        let target = seek_step(base, delta, d);
        self.commit_seek(media, t, target, cx);
        cx.notify();
    }

    fn commit_seek(&mut self, media: MediaKey, from: f64, target: f64, cx: &mut Context<Self>) {
        self.pending_seek = Some(PendingSeek {
            media,
            from,
            target,
            sent_at: Instant::now(),
        });
        self.state.read(cx).seek_to(target);
    }

    // ---- volume slider ---------------------------------------------------------------------

    fn np_volume(
        &self,
        theme: &Theme,
        volume: f64,
        muted: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ratio = if muted {
            0.0
        } else {
            (volume / 100.0).clamp(0.0, 1.0) as f32
        };
        let glyph = if muted || volume <= 0.5 {
            Icon::VolumeMuted
        } else {
            Icon::VolumeHigh
        };
        let tip = if muted { "Unmute (M)" } else { "Mute (M)" };
        let mute_btn = icon_button_sized(theme, glyph, true, UTIL, UTIL_ICON)
            .id("np-mute")
            .tooltip(text_tooltip(tip))
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |s, cx| s.builtin_toggle_mute(cx));
                this.bump_activity(cx);
            }));
        let dragging = self.vol_dragging;
        let slider = div()
            .id("np-vol-slider")
            .relative()
            .w(px(VOL_W))
            .h(px(UTIL))
            .flex()
            .items_center()
            .cursor_pointer()
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(VOL_TRACK_H))
                    .rounded_full()
                    .bg(ink(TRACK_INK))
                    .child(
                        div()
                            .h_full()
                            .w(relative(ratio))
                            .rounded_full()
                            .bg(theme.solid),
                    ),
            )
            .child(knob(theme, ratio, VOL_KNOB, UTIL))
            .child(drag_tracker(
                self.vol_slot.clone(),
                dragging,
                cx.entity().downgrade(),
                NowPlayingPage::vol_moved,
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    this.vol_dragging = true;
                    this.bump_activity(cx);
                    this.vol_moved(ev.position, false, window, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseUpEvent, window, cx| {
                    this.vol_moved(ev.position, true, window, cx);
                }),
            );
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_2XS))
            .child(mute_btn)
            .child(slider)
            .into_any_element()
    }

    fn vol_moved(&mut self, at: Point<Pixels>, done: bool, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(bounds) = self.vol_slot.get() {
            let ratio = fraction(at.x, bounds, 0.0);
            let vol = f64::from(ratio) * 100.0;
            self.state
                .update(cx, |s, cx| s.builtin_set_volume(vol, done, cx));
        }
        if done {
            self.vol_dragging = false;
            cx.notify();
        }
    }

    // ---- the buttons -----------------------------------------------------------------------

    /// The player in the middle, the volume at the left, subtitles and full screen at the right.
    /// `left` takes the place of the volume: the file to recognize. Equal sides keep the round button under the middle
    /// of the carousel.
    pub(super) fn np_controls(
        &self,
        theme: &Theme,
        menu_theme: &Theme,
        p: &Playing,
        left: Option<AnyElement>,
        buttons: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        // The icons line up with the ends of the bar above them.
        const HANG: f32 = (UTIL_ICON - UTIL) / 2.0;
        let (active, full, volume, muted, tracks) = {
            let s = self.state.read(cx);
            let b = &s.builtin;
            (b.active, b.theater, b.volume, b.muted, b.tracks.clone())
        };
        let here = p.live || p.buffering;
        let builtin = self.state.read(cx).builtin.is_on();
        let volume = (builtin && here).then(|| self.np_volume(theme, volume, muted, cx));
        let tracks = (active && here)
            .then(|| self.np_tracks_button(theme, menu_theme, UTIL, UTIL_ICON, &tracks, cx));
        let view = (builtin && here).then(|| {
            let (glyph, tip) = if full {
                (Icon::FullscreenExit, "Exit full screen (F)")
            } else {
                (Icon::Fullscreen, "Full screen (F)")
            };
            icon_button_sized(theme, glyph, true, UTIL, UTIL_ICON)
                .id("np-fullscreen")
                .tooltip(text_tooltip(tip))
                .on_click(cx.listener(move |this, _, _, cx| this.set_fullscreen(!full, cx)))
        });
        let (volume_left, volume_right) = match left {
            None => (volume, None),
            Some(_) => (None, volume),
        };
        let side = || div().flex_1().min_w_0().flex().flex_row().items_center();
        div()
            .h(px(ROUND))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_MD))
            .child(
                side()
                    .children(left)
                    .children(volume_left.map(|el| div().ml(px(HANG)).child(el))),
            )
            .child(buttons)
            .child(
                side()
                    .justify_end()
                    .gap(px(layout::SPACE_XS))
                    .when(builtin && here, |el| el.mr(px(HANG)))
                    .children(volume_right)
                    .children(tracks)
                    .children(view),
            )
    }

    /// Full screen, or back in the card. From another episode in the carousel it goes back to the
    /// one that plays first.
    pub(super) fn set_fullscreen(&mut self, full: bool, cx: &mut Context<Self>) {
        self.tracks_open = false;
        self.score_open = false;
        if full {
            self.centre.forget();
        }
        self.bump_activity(cx);
        self.state
            .update(cx, |s, cx| s.set_player_fullscreen(full, cx));
        cx.notify();
    }

    /// A click on the video pauses it, a second one makes it full screen or puts it back.
    pub(super) fn click_video(&mut self, clicks: usize, cx: &mut Context<Self>) {
        self.bump_activity(cx);
        // The second click also takes back what the first one did.
        self.state.read(cx).builtin_toggle_pause();
        if clicks == 2 {
            let full = self.state.read(cx).builtin.theater;
            self.set_fullscreen(!full, cx);
        }
    }

    /// At the top right: the score after the last episode, the list when it has something to ask
    /// or to take back, and Close.
    pub(super) fn np_corner(
        &self,
        theme: &Theme,
        p: &Playing,
        score: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Div {
        let list = p
            .recognized
            .as_ref()
            .and_then(|_| p.standing.button())
            .map(|b| self.np_watched(theme, b, cx));
        let close = corner_button(theme, Icon::Close, theme.border_strong, theme.text_muted)
            .id("np-close")
            .child("Close")
            .on_click(cx.listener(|this, _, _, cx| {
                this.tracks_open = false;
                this.score_open = false;
                this.state.update(cx, |s, cx| s.stop_watching(cx));
            }));
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_SM))
            .children(score)
            .children(list)
            .child(close)
    }

    /// The episode that plays while the carousel is at another one, in the bar that shows it on
    /// the other pages: a click goes back to it.
    pub(super) fn np_mini(
        &self,
        theme: &Theme,
        p: &Playing,
        show: &Show,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let n = p.standing.episodes.1;
        let frame = {
            let b = &self.state.read(cx).builtin;
            b.active
                .then(|| b.surface.frame().map(|f| (f, b.surface.dims())))
                .flatten()
        };
        let picture = match frame {
            // Too small to draw the video for.
            Some((frame, dims)) => {
                video_view(Some(frame), dims, thumb_radius(), |_, _| {}).into_any_element()
            }
            None => {
                let e = self.episode(show, p, n, cx);
                let art = self.np_image(show, &e, false, cx);
                div()
                    .size_full()
                    .children(art.map(|art| {
                        img(art)
                            .size_full()
                            .object_fit(ObjectFit::Cover)
                            .rounded(px(thumb_radius()))
                    }))
                    .into_any_element()
            }
        };
        let time = match p.position.filter(|(_, of)| *of > 0.0) {
            _ if p.buffering => "Buffering".to_string(),
            Some((at, of)) => {
                format!("{} / {}", clock(self.shown_position(p, at)), clock(of))
            }
            None => String::new(),
        };
        let (glyph, tip) = if p.paused {
            (Icon::PlayFilled, "Play")
        } else {
            (Icon::PauseFilled, "Pause")
        };
        let paused = p.paused;
        let pause = p.live.then(|| {
            icon_button(theme, glyph, true)
                .id("np-mini-pause")
                .tooltip(text_tooltip(tip))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.state.read(cx).set_paused(!paused);
                }))
        });
        let full = self.state.read(cx).builtin.is_on().then(|| {
            icon_button(theme, Icon::Fullscreen, true)
                .id("np-mini-fullscreen")
                .tooltip(text_tooltip("Full screen (F)"))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.set_fullscreen(true, cx);
                }))
        });
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(layout::SPACE_2XS))
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("Episode {n}")),
            )
            .child(
                div()
                    .truncate()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .font_features(tabular())
                    .text_color(theme.text_muted)
                    .child(time),
            );
        let bar = bar(theme)
            .id("np-mini-back")
            .mt_0()
            .cursor_pointer()
            .child(thumb(theme, picture))
            .child(words)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .gap(px(layout::SPACE_XS))
                    .children(pause)
                    .children(full),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.look_at(n, cx)));
        div()
            .absolute()
            .left(px(layout::SPACE_LG))
            .right(px(layout::SPACE_LG))
            .bottom(px(layout::SPACE_LG))
            .child(bar)
            .into_any_element()
    }

    /// The score, to give once the last episode is over (#417).
    pub(super) fn np_score_select(
        &self,
        theme: &Theme,
        id: AnimeId,
        current: u8,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fmt = self.state.read(cx).score_format();
        let open = self.score_open;
        let trigger = score_trigger(theme, fmt.format_or(current, "No score"), open)
            .id("np-score-trigger")
            .on_click(cx.listener(|this, _, _, cx| {
                this.tracks_open = false;
                this.score_open = !this.score_open;
                this.bump_activity(cx);
                cx.notify();
            }));
        let popover = open.then(|| {
            let field = score_field(
                ("np-score-field", id.0 as usize),
                fmt,
                cx.listener(move |this, v: &u8, _, cx| {
                    this.score_open = false;
                    this.state.update(cx, |s, cx| s.set_score(id, *v, cx));
                    cx.notify();
                }),
            );
            let menu = popover_card(theme)
                .min_w(px(SCORE_W))
                .when(field.is_some(), |el| el.w(px(SCORE_W)))
                .children(field)
                .child(menu_list("np-score-list").children(
                    fmt.choices(Some(current)).into_iter().map(|(v, l, on)| {
                        select_row(
                            theme,
                            score_text(theme, if v == 0 { "No score".to_string() } else { l }),
                            on,
                        )
                        .id(ElementId::from(SharedString::from(format!("np-score-{v}"))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.score_open = false;
                            this.state.update(cx, |s, cx| s.set_score(id, v, cx));
                            cx.notify();
                        }))
                    }),
                ));
            float(
                "np-score-menu",
                menu,
                layout::CONTROL_H + layout::SPACE_SM,
                cx.listener(|this, _, _, cx| {
                    this.score_open = false;
                    cx.notify();
                }),
            )
        });
        div()
            .relative()
            .flex_none()
            .w(px(SCORE_W))
            .child(trigger)
            .children(popover)
            .into_any_element()
    }

    /// The one button for the list (NP-05).
    fn np_watched(&self, theme: &Theme, b: Watched, cx: &mut Context<Self>) -> AnyElement {
        let (line, mark) = match (b.undo, b.asks) {
            (_, true) => (theme.accent, theme.accent),
            (true, _) => (theme.border_strong, theme.accent),
            _ => (theme.border_strong, theme.text_muted),
        };
        corner_button(theme, Icon::Check, line, mark)
            .id("np-watched")
            .child(b.text)
            .when(b.undo, |el| {
                el.child(div().text_color(theme.text_muted).child("Undo"))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |s, cx| {
                    if b.undo {
                        s.undo_commit(cx)
                    } else {
                        s.accept_update(cx)
                    }
                });
            }))
            .into_any_element()
    }

    /// While the file was not recognized: the anime in the middle, or search on.
    pub(super) fn np_choose(
        &self,
        theme: &Theme,
        id: Option<AnimeId>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this_is_it = id.map(|id| {
            word_button(theme, Icon::Check, theme.accent, theme.accent)
                .id("np-choose")
                .child("This is it")
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.emit(NowPlayingEvent::Picked);
                    this.state.update(cx, |s, cx| s.set_now_playing(id, cx));
                }))
        });
        let search = icon_button_sized(theme, Icon::Search, true, SIDE, 20.0)
            .id("np-search")
            .tooltip(text_tooltip("Search"))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(NowPlayingEvent::SearchForMore)));
        div()
            .flex()
            .flex_row()
            .gap(px(layout::SPACE_XS))
            .children(this_is_it)
            .child(search)
            .into_any_element()
    }

    /// The round button, and while something plays the ones around it. `mid`: the episode in the
    /// middle; without one the file was not recognized. `sequel`: centered on the sequel card.
    pub(super) fn np_buttons(
        &self,
        theme: &Theme,
        p: &Playing,
        mid: Option<(&Show, &Episode)>,
        sequel: Option<&SequelCard>,
        cx: &mut Context<Self>,
    ) -> Div {
        let row = div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_SM));
        let round = self.np_round(theme, p, mid, sequel, cx);
        if !p.live {
            return row.child(round);
        }
        let can_seek = p.position.is_some_and(|(_, d)| d > 0.0);
        let seek = |glyph, tip, by: f64| {
            side_button(theme, glyph, tip, can_seek).when(can_seek, |el| {
                el.on_click(cx.listener(move |this, _, _, cx| {
                    this.step_seek(by, cx);
                    this.bump_activity(cx);
                }))
            })
        };
        let (first, last) = p.standing.episodes;
        let of = |n: u32| mid.filter(|(s, _)| (s.episodes.0..=s.episodes.1).contains(&n) && n > 0);
        let go = |glyph, tip, n: u32| {
            let id = of(n).map(|(show, _)| show.id);
            side_button(theme, glyph, tip, id.is_some()).when_some(id, |el, id| {
                el.on_click(cx.listener(move |this, _, _, cx| {
                    this.go_to(id, n, cx);
                    this.bump_activity(cx);
                }))
            })
        };
        row.child(go(
            Icon::SkipPrevious,
            "Previous episode",
            first.saturating_sub(1),
        ))
        .child(seek(Icon::SeekBack, "Back 10 seconds", -SEEK_STEP_SECS))
        .child(round)
        .child(seek(
            Icon::SeekForward,
            "Forward 10 seconds",
            SEEK_STEP_SECS,
        ))
        .child(go(Icon::SkipNext, "Next episode", last + 1))
    }

    /// Play episode `n`, also while it downloads, or show that it is not in the library.
    fn go_to(&mut self, id: AnimeId, n: u32, cx: &mut Context<Self>) {
        let s = self.state.read(cx);
        let there = s.library().is_some_and(|l| l.find_episode(id, n).is_some());
        if there || s.can_stream(id, n) {
            self.state.update(cx, |s, cx| s.play_episode(id, n, cx));
        } else {
            self.look_at(n, cx);
        }
    }

    fn np_round(
        &self,
        theme: &Theme,
        p: &Playing,
        mid: Option<(&Show, &Episode)>,
        sequel: Option<&SequelCard>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        if let Some(seq) = sequel {
            let seq_id = seq.id;
            let seq_anime = seq.anime.clone();
            let on_list = seq.on_list;
            let (glyph, tip) = if on_list {
                (Icon::ArrowRight, "Open anime")
            } else {
                (Icon::Plus, "Add to Planning")
            };
            return round_plate(theme, glyph, tip, true).on_click(cx.listener(
                move |this, _, _, cx| {
                    if on_list {
                        this.open_details(seq_id, cx);
                    } else {
                        let anime = seq_anime.clone();
                        this.state.update(cx, |s, cx| match anime {
                            Some(a) => s.add_to_list(&a, ListStatus::Planning, cx),
                            None => s.set_status(seq_id, ListStatus::Planning, cx),
                        });
                        cx.notify();
                    }
                },
            ));
        }
        if p.buffering {
            let pending = self.state.read(cx).builtin.pending_stream;
            if pending.is_some_and(|p| p.step == PendingStep::Pick) {
                return round_plate(theme, Icon::Magnet, "Releases", true).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.state
                            .update(cx, |s, cx| s.stream_try_another_release(cx));
                    },
                ));
            }
            return round_plate(theme, Icon::Spinner, "Buffering", false);
        }
        let of = mid.filter(|_| !p.live).map(|(s, e)| (s.id, e.n));
        let stream = &self.state.read(cx).builtin.stream;
        let stalled = stream.as_ref().is_some_and(|st| st.stalled);
        let (glyph, tip, can) = match mid.filter(|_| !p.live) {
            Some((_, e)) => round(&e.offer),
            None if p.paused => (Icon::PlayFilled, "Play", true),
            None if stalled => (Icon::Spinner, "Buffering", true),
            None => (Icon::PauseFilled, "Pause", true),
        };
        let paused = p.paused;
        round_plate(theme, glyph, tip, can).when(can, |el| {
            el.on_click(cx.listener(move |this, _, _, cx| {
                this.bump_activity(cx);
                match of {
                    None => this.state.read(cx).set_paused(!paused),
                    Some((id, n)) if glyph == Icon::StopFilled => {
                        this.state.update(cx, |s, cx| s.stop_download(id, n, cx))
                    }
                    Some((_, n)) => this.act(n, cx),
                }
            }))
        })
    }
}

fn round_plate(theme: &Theme, glyph: Icon, tip: &'static str, can: bool) -> gpui::Stateful<Div> {
    let el = div()
        .relative()
        .size(px(ROUND))
        .mx(px(layout::SPACE_SM))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(theme.solid)
        .text_color(theme.on_solid)
        .occlude();
    let el = if can { focus::control(el, theme) } else { el };
    el.id("np-round")
        .when(can, |el| {
            el.cursor_pointer().child(wash_layer(
                "np-round-wash",
                theme.on_solid.opacity(0.10),
                theme.on_solid.opacity(0.18),
                ROUND / 2.0,
            ))
        })
        .map(|el| match glyph {
            Icon::Spinner => el.child(spinner("np-round-spin", ROUND_ICON, theme.on_solid)),
            _ => el.child(icon(glyph).size(px(ROUND_ICON))),
        })
        .when(!can && glyph != Icon::Spinner, |el| el.opacity(0.35))
        .child(
            seiton_ui::clip::layer(ROUND / 2.0)
                .id(tip)
                .tooltip(text_tooltip(tip)),
        )
}

fn side_button(
    theme: &Theme,
    glyph: Icon,
    tip: &'static str,
    enabled: bool,
) -> gpui::Stateful<Div> {
    icon_button_sized(theme, glyph, enabled, SIDE, SIDE_ICON)
        .id(tip)
        .tooltip(text_tooltip(tip))
}

/// The knob of a bar in a row `row` high, its middle where the filled part ends.
fn knob(theme: &Theme, ratio: f32, size: f32, row: f32) -> Div {
    div()
        .absolute()
        .top(px((row - size) / 2.0))
        .left(relative(ratio))
        .ml(px(-size / 2.0))
        .size(px(size))
        .rounded_full()
        .bg(theme.solid)
        .shadow_sm()
}

/// The bar itself, filled up to `done`.
fn track(fill: Hsla, done: Option<f32>) -> Div {
    track_with_segments(fill, fill, done, &[], &[], 0.0)
}

/// Like [`track`], painting downloaded stream piece segments underneath the playback progress
/// (#412) and subtle chapter notches on top (#408).
fn track_with_segments(
    fill: Hsla,
    notch_bg: Hsla,
    done: Option<f32>,
    segments: &[(f32, f32)],
    chapters: &[Chapter],
    duration: f64,
) -> Div {
    let notches = (duration > 0.0).then(|| {
        chapters
            .iter()
            .filter(|c| c.time > 1.0 && c.time < duration - 1.0)
            .map(|c| {
                let frac = (c.time / duration).clamp(0.0, 1.0) as f32;
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(frac))
                    .w(px(2.0))
                    .bg(notch_bg.opacity(0.7))
            })
            .collect::<Vec<_>>()
    });
    div()
        .relative()
        .w_full()
        .h(px(TRACK))
        .rounded_full()
        .bg(ink(TRACK_INK))
        .children(segments.iter().filter(|(s, e)| e > s).map(|&(s, e)| {
            let s = s.clamp(0.0, 1.0);
            let w = (e.clamp(0.0, 1.0) - s).max(0.0);
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(s))
                .w(relative(w))
                .rounded_full()
                .bg(fill.opacity(0.28))
        }))
        .children(done.map(|done| {
            div()
                .relative()
                .h_full()
                .w(relative(done.clamp(0.0, 1.0)))
                .rounded_full()
                .bg(fill)
        }))
        .children(notches.into_iter().flatten())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_round_button_plays_downloads_or_stops() {
        let offer = |action, click, download| {
            round(&EpisodeOffer {
                action,
                click,
                download,
                loading: None,
            })
        };
        let play = offer(EpisodeAction::Play, EpisodeClick::Play, None);
        assert_eq!(play, (Icon::PlayFilled, "Play", true));
        for click in [EpisodeClick::Download, EpisodeClick::Pick] {
            let missing = offer(EpisodeAction::Download, click, None);
            assert_eq!(missing, (Icon::Download, "Download", true));
        }
        let runs = EpisodeDownload::Running {
            progress: 0.6,
            paused: false,
            download_speed: 0,
            eta: None,
            client: seiton_torrent::ClientKind::QBittorrent,
            hash: String::new(),
        };
        let runs = offer(EpisodeAction::Pause, EpisodeClick::Download, Some(runs));
        assert_eq!(runs, (Icon::StopFilled, "Cancel download", true));
        // Not aired, on a disconnected drive, being searched for: nothing to press.
        assert!(!offer(EpisodeAction::NotAired, EpisodeClick::Nothing, None).2);
        assert!(!offer(EpisodeAction::Download, EpisodeClick::Nothing, None).2);
        assert!(!offer(EpisodeAction::Searching, EpisodeClick::Download, None).2);
    }

    #[test]
    fn clocks() {
        assert_eq!(clock(754.9), "12:34");
        assert_eq!(clock(5.0), "0:05");
        assert_eq!(clock(3725.0), "1:02:05");
        assert_eq!(clock(-3.0), "0:00");
    }

    #[test]
    fn pending_seek_holds_until_mpv_catches_up_or_media_changes() {
        let m1: MediaKey = Some((Some("/ep1.mkv".into()), None));
        let m2: MediaKey = Some((Some("/ep2.mkv".into()), None));
        let t0 = Instant::now();
        let pending = PendingSeek {
            media: m1.clone(),
            from: 100.0,
            target: 500.0,
            sent_at: t0,
        };
        assert_eq!(pending.active(&m1, Some((100.5, 1440.0)), t0), Some(500.0));
        assert_eq!(pending.active(&m1, Some((500.2, 1440.0)), t0), None);
        assert_eq!(pending.active(&m2, Some((10.0, 1440.0)), t0), None);
        assert_eq!(pending.active(&None, None, t0), None);
        assert_eq!(
            pending.active(&m1, Some((100.5, 1440.0)), t0 + PENDING_SEEK_TIMEOUT),
            None
        );
    }

    #[test]
    fn seek_step_clamps_to_duration() {
        assert_eq!(seek_step(5.0, -10.0, 1440.0), 0.0);
        assert_eq!(seek_step(100.0, -10.0, 1440.0), 90.0);
        assert_eq!(seek_step(1435.0, 10.0, 1440.0), 1440.0);
    }

    #[test]
    fn drag_pill_stays_inside_bar() {
        assert_eq!(drag_pill_left(0.0, 400.0, 46.0), 0.0);
        assert_eq!(drag_pill_left(1.0, 400.0, 46.0), 400.0 - 46.0);
        assert_eq!(drag_pill_left(1.0, 400.0, 58.0), 400.0 - 58.0);
        let mid = drag_pill_left(0.5, 400.0, 46.0);
        assert!((mid - (200.0 - 23.0)).abs() < 0.01);
    }

    #[test]
    fn chapter_lookup_finds_active_segment() {
        let chapters = vec![
            Chapter {
                title: "Opening".into(),
                time: 0.0,
            },
            Chapter {
                title: "Part A".into(),
                time: 90.0,
            },
            Chapter {
                title: "Ending".into(),
                time: 1350.0,
            },
        ];
        assert_eq!(chapter_at(&chapters, 12.0), Some("Opening"));
        assert_eq!(chapter_at(&chapters, 90.0), Some("Part A"));
        assert_eq!(chapter_at(&chapters, 1400.0), Some("Ending"));
        assert_eq!(chapter_at(&[], 10.0), None);
    }
}
