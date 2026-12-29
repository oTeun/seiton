//! The bar and the row of buttons of the Now Playing page (NP-01, NP-05).

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, MouseUpEvent, ParentElement as _, Pixels, Point,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
    relative,
};
use seiton_core::AnimeId;
use seiton_ui::button::icon_button_sized;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::episode::EpisodeAction;
use seiton_ui::focus;
use seiton_ui::hover::wash_layer;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::loader::spinner;
use seiton_ui::theme::{Theme, ink, layout, wash, wash_level};
use seiton_ui::typography::{tabular, ui_size};

use super::watched::{Bar, Watched, percent};
use super::{Episode, MediaKey, NowPlayingEvent, NowPlayingPage, Playing, Show};
use crate::episode_downloads::{EpisodeClick, EpisodeDownload, EpisodeOffer};
use crate::pages::slider::{drag_tracker, fraction};

/// Height of the bar's row, all of which seeks.
const BAR_ROW: f32 = 28.0;
/// Thickness of the bar, and how much of its track shows.
const TRACK: f32 = 8.0;
const TRACK_INK: f32 = 0.16;
/// Diameter of the playback bar's seek knob.
const SEEK_KNOB: f32 = 16.0;
/// The check on the bar where the episode is marked.
const MARK: f32 = 24.0;
/// Step for the back/forward skip buttons, in seconds.
const SEEK_STEP_SECS: f64 = 10.0;
/// Maximum time to hold an optimistic seek target if mpv does not answer.
const PENDING_SEEK_TIMEOUT: Duration = Duration::from_secs(2);
/// The buttons and their icons; the round one in the middle is the largest.
const SIDE: f32 = 44.0;
const SIDE_ICON: f32 = 22.0;
const ROUND: f32 = 56.0;
const ROUND_ICON: f32 = 26.0;

/// Target time for a relative step (`+10 s` / `-10 s`), clamped to `0..=duration`.
fn seek_step(current: f64, delta: f64, duration: f64) -> f64 {
    (current + delta).clamp(0.0, duration.max(0.0))
}

/// Left offset of the floating time pill above the seek knob, clamped inside the bar.
fn drag_pill_left(ratio: f32, bar_w: f32, knob: f32, label_len: usize) -> f32 {
    if bar_w <= 0.0 {
        return 0.0;
    }
    let pill_w = if label_len > 5 { 58.0 } else { 46.0 };
    let center = (knob / 2.0) + ratio.clamp(0.0, 1.0) * (bar_w - knob).max(0.0);
    (center - pill_w / 2.0).clamp(0.0, (bar_w - pill_w).max(0.0))
}

/// Active drag on the playback seek bar.
#[derive(Clone, Debug)]
pub(super) struct SeekDrag {
    media: MediaKey,
    secs: f64,
    duration: f64,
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
fn clock(secs: f64) -> String {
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
    if offer.download.as_ref().is_some_and(EpisodeDownload::stops) {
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

/// The button for the list: `line` around it, `mark` for its check.
fn list_button(theme: &Theme, line: Hsla, mark: Hsla, clicks: bool) -> Div {
    let el = div()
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
        .child(icon(Icon::Check).size(px(18.0)).text_color(mark));
    if clicks {
        focus::control(el, theme)
            .cursor_pointer()
            .hover(|s| s.bg(wash(wash_level::HOVER)))
    } else {
        el
    }
}

impl NowPlayingPage {
    /// Another file is open, or mpv got to where it was sent.
    pub(super) fn forget_old_seeks(&mut self, p: &Playing) {
        self.seek_drag.take_if(|d| d.media != p.media);
        self.pending_seek
            .take_if(|s| s.active(&p.media, p.position, Instant::now()).is_none());
    }

    // ---- the bar ---------------------------------------------------------------------------

    /// Words, the bar and a number, always in the same place.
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
        match bar {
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
            Bar::Download { text, done } => row
                .child(words().child(text.clone()))
                .child(div().flex_1().child(track(theme.accent, *done)))
                .children(done.map(|done| right(percent(done)))),
            Bar::Empty => row,
        }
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

    /// Interactive playback bar: taller hit area, hover knob, drag time pill, and the check where
    /// the episode is marked (NP-09).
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
        let mark = mark.map(|percent| {
            div()
                .id("np-mark")
                .absolute()
                .top(px((BAR_ROW - MARK) / 2.0))
                .left(relative(f32::from(percent) / 100.0))
                .ml(px(-MARK / 2.0))
                .size(px(MARK))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_2()
                .border_color(theme.accent)
                .bg(theme.bg)
                .text_color(theme.accent)
                .child(icon(Icon::Check).size(px(13.0)))
                .tooltip(text_tooltip(format!("Watched at {percent}%")))
        });
        let knob = div()
            .absolute()
            .inset_0()
            .right(px(SEEK_KNOB))
            .flex()
            .items_center()
            .child(
                div()
                    .relative()
                    .left(relative(ratio))
                    .size(px(SEEK_KNOB))
                    .flex_none()
                    .rounded_full()
                    .bg(theme.solid)
                    .shadow_sm()
                    .opacity(if dragging { 1.0 } else { 0.0 })
                    .group_hover("np-seek", |s| s.opacity(1.0)),
            );
        let pill = dragging.then(|| {
            let label = clock(at);
            let bar_w = self
                .seek_slot
                .get()
                .map_or(0.0, |b| f32::from(b.size.width));
            div()
                .absolute()
                .top(px(-24.0))
                .left(px(drag_pill_left(ratio, bar_w, SEEK_KNOB, label.len())))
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
        let segments: Vec<(f32, f32)> = self
            .state
            .read(cx)
            .builtin
            .stream
            .as_ref()
            .map(|st| st.stats.segments.clone())
            .unwrap_or_default();
        div()
            .id("np-seek-bar")
            .group("np-seek")
            .relative()
            .flex_1()
            .h(px(BAR_ROW))
            .flex()
            .items_center()
            .cursor_pointer()
            .child(track_with_segments(theme.solid, Some(ratio), &segments))
            .child(drag_tracker(
                self.seek_slot.clone(),
                dragging,
                cx.entity().downgrade(),
                NowPlayingPage::seek_moved,
            ))
            .children(mark)
            .child(knob)
            .children(pill)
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
        let ratio = fraction(at.x, bounds, SEEK_KNOB / 2.0);
        drag.secs = f64::from(ratio) * drag.duration;
        cx.notify();
    }

    fn step_seek(&mut self, delta: f64, cx: &mut Context<Self>) {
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

    // ---- the buttons -----------------------------------------------------------------------

    /// The list at the left, the player in the middle, stop at the right. Equal sides keep the
    /// round button under the middle of the carousel.
    pub(super) fn np_controls(
        &self,
        theme: &Theme,
        list: Option<AnyElement>,
        buttons: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        let expand = (self.state.read(cx).builtin.active
            && self.state.read(cx).now.finished().is_none())
        .then(|| {
            side_button(theme, Icon::Fullscreen, "Full player", true).on_click(cx.listener(
                |this, _, _, cx| {
                    this.state
                        .update(cx, |s, cx| s.set_builtin_theater(true, cx));
                },
            ))
        });
        let stop = side_button(theme, Icon::Close, "Stop watching", true)
            // The icon lines up with the end of the bar above it.
            .mr(px((SIDE_ICON - SIDE) / 2.0))
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |s, cx| s.stop_watching(cx));
            }));
        let side = || div().flex_1().min_w_0().flex().flex_row();
        div()
            .h(px(ROUND))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_LG))
            .child(side().children(list))
            .child(buttons)
            .child(
                side()
                    .justify_end()
                    .gap(px(layout::SPACE_XS))
                    .children(expand)
                    .child(stop),
            )
    }

    /// The one button for the list (NP-05).
    pub(super) fn np_watched(
        &self,
        theme: &Theme,
        b: Watched,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (line, mark) = match (b.asks, b.on) {
            (true, _) => (theme.accent, theme.accent),
            (_, true) => (theme.border, theme.accent),
            _ => (theme.border_strong, theme.text_muted),
        };
        let clicks = !b.on || b.undo;
        list_button(theme, line, mark, clicks)
            .id("np-watched")
            .child(b.text)
            .when(b.undo, |el| {
                el.child(
                    div()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(theme.text_muted)
                        .child("Undo"),
                )
            })
            .when(clicks, |el| {
                el.on_click(cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |s, cx| {
                        if b.undo {
                            s.undo_commit(cx)
                        } else {
                            s.accept_update(cx)
                        }
                    });
                }))
            })
            .into_any_element()
    }

    /// In its place while the file was not recognized: the anime in the middle, or search on.
    pub(super) fn np_choose(
        &self,
        theme: &Theme,
        id: Option<AnimeId>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this_is_it = id.map(|id| {
            list_button(theme, theme.accent, theme.accent, true)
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
    /// middle; without one the file was not recognized.
    pub(super) fn np_buttons(
        &self,
        theme: &Theme,
        p: &Playing,
        mid: Option<(&Show, &Episode)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let row = div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_SM));
        let round = self.np_round(theme, p, mid, cx);
        if !p.live {
            return row.child(round);
        }
        let can_seek = p.position.is_some_and(|(_, d)| d > 0.0);
        let seek = |glyph, tip, by: f64| {
            side_button(theme, glyph, tip, can_seek).when(can_seek, |el| {
                el.on_click(cx.listener(move |this, _, _, cx| this.step_seek(by, cx)))
            })
        };
        let (first, last) = p.standing.episodes;
        let of = |n: u32| mid.filter(|(s, _)| (s.episodes.0..=s.episodes.1).contains(&n) && n > 0);
        let go = |glyph, tip, n: u32| {
            let id = of(n).map(|(show, _)| show.id);
            side_button(theme, glyph, tip, id.is_some()).when_some(id, |el, id| {
                el.on_click(cx.listener(move |this, _, _, cx| this.go_to(id, n, cx)))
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

    /// Play episode `n`, or show that it is not in the library.
    fn go_to(&mut self, id: AnimeId, n: u32, cx: &mut Context<Self>) {
        let library = self.state.read(cx).library();
        if library.is_some_and(|l| l.find_episode(id, n).is_some()) {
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
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let of = mid.filter(|_| !p.live).map(|(s, e)| (s.id, e.n));
        let (glyph, tip, can) = match mid.filter(|_| !p.live) {
            Some((_, e)) => round(&e.offer),
            None if p.paused => (Icon::PlayFilled, "Play", true),
            None => (Icon::PauseFilled, "Pause", true),
        };
        let paused = p.paused;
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
            // A tooltip that shows keeps its words, so it goes with what the button does; the
            // button itself keeps its id, and with it the keyboard focus.
            .child(
                seiton_ui::clip::layer(ROUND / 2.0)
                    .id(tip)
                    .tooltip(text_tooltip(tip)),
            )
            .when(can, |el| {
                el.on_click(cx.listener(move |this, _, _, cx| match of {
                    None => this.state.read(cx).set_paused(!paused),
                    Some((id, n)) if glyph == Icon::StopFilled => {
                        this.state.update(cx, |s, cx| s.stop_download(id, n, cx))
                    }
                    Some((_, n)) => this.act(n, cx),
                }))
            })
    }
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

/// The bar itself, filled up to `done`.
fn track(fill: Hsla, done: Option<f32>) -> Div {
    track_with_segments(fill, done, &[])
}

/// Like [`track`], painting downloaded stream piece segments underneath the playback progress (#412).
fn track_with_segments(fill: Hsla, done: Option<f32>, segments: &[(f32, f32)]) -> Div {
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
        // Stale ticks from the old position keep the target held.
        assert_eq!(pending.active(&m1, Some((100.5, 1440.0)), t0), Some(500.0));
        // Once mpv answers near the target, it settles.
        assert_eq!(pending.active(&m1, Some((500.2, 1440.0)), t0), None);
        // Switching or closing media clears it immediately.
        assert_eq!(pending.active(&m2, Some((10.0, 1440.0)), t0), None);
        assert_eq!(pending.active(&None, None, t0), None);
        // Safety timeout clears it if mpv never answers.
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
        assert_eq!(drag_pill_left(0.0, 400.0, SEEK_KNOB, 4), 0.0);
        assert_eq!(drag_pill_left(1.0, 400.0, SEEK_KNOB, 4), 400.0 - 46.0);
        assert_eq!(drag_pill_left(1.0, 400.0, SEEK_KNOB, 7), 400.0 - 58.0);
        let mid = drag_pill_left(0.5, 400.0, SEEK_KNOB, 5);
        assert!((mid - (200.0 - 23.0)).abs() < 0.01);
    }
}
