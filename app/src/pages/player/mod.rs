//! Built-in libmpv theater view inside `Page::NowPlaying` (#408, #409, #410).
//!
//! Full-window video surface with auto-hiding controls, chapter-aware seek bar, unified subtitle
//! and audio tracks menu, top-right watched indicator pill, and full keyboard control. Automatically
//! animates down into the Now Playing episode carousel when an episode enters its ending (#414).

mod controls;
mod tracks;
mod watched_pill;

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    ClickEvent, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement, MouseButton,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point, Render,
    StatefulInteractiveElement as _, Styled as _, Window, black, div,
};
use seiton_core::AnimeId;
use seiton_mapping::AnimeMapping;
use seiton_player::Phase;
use seiton_ui::theme::Theme;
use seiton_ui::video::video_view;

use crate::actions::{
    PLAYER_CONTEXT, PlayerSeekBack, PlayerSeekForward, PlayerStop, PlayerToggleFullscreen,
    PlayerToggleMute, PlayerTogglePause, PlayerVolumeDown, PlayerVolumeUp,
};
use crate::pages::slider::Slot;
use crate::player_runtime::VideoFrameTick;
use crate::playing::PlaybackTick;
use crate::state::AppState;

/// Hide controls after this much pointer inactivity while playing (#408).
const IDLE_HIDE: Duration = Duration::from_millis(2500);
/// Keep the "Episode N watched" pill on screen for this long before fading out (#410).
const WATCHED_PILL_TTL: Duration = Duration::from_secs(6);
/// Arrow / button seek step in seconds (#408).
pub(super) const SEEK_STEP: f64 = 10.0;
/// Up / Down arrow volume step in percent (#408).
const VOLUME_STEP: f64 = 5.0;

/// Active drag on the player seek bar.
#[derive(Clone, Debug)]
pub(super) struct SeekDrag {
    pub secs: f64,
    pub duration: f64,
}

/// Active hover over the player seek bar (for timestamp + chapter preview).
#[derive(Clone, Debug)]
pub(super) struct SeekHover {
    pub ratio: f32,
    pub secs: f64,
}

pub struct PlayerPage {
    pub(super) state: Entity<AppState>,
    pub(super) focus: FocusHandle,
    /// When the pointer last moved inside the player (controls auto-hide after [`IDLE_HIDE`]).
    last_activity: Instant,
    activity_gen: u64,
    /// Pointer is hovering over the top or bottom controls bar (keeps controls visible).
    controls_hovered: bool,
    /// Tracks popover menu (Subtitles + Audio) is open (#409).
    pub(super) tracks_open: bool,
    /// Interactive seek bar state.
    pub(super) seek_slot: Slot,
    pub(super) seek_drag: Option<SeekDrag>,
    pub(super) seek_hover: Option<SeekHover>,
    /// Interactive volume slider state.
    pub(super) vol_slot: Slot,
    pub(super) vol_dragging: bool,
    /// Window drag tracking when dragging by the top bar in windowed mode.
    pub(super) titlebar_drag: bool,
    /// Last render size sent to libmpv so resize callbacks stay deduplicated.
    last_render_size: std::rc::Rc<std::cell::Cell<(u32, u32)>>,
    /// Timestamp when the current episode transitioned to `Phase::Committed` (#410).
    committed_seen: Option<(u32, Instant)>,
    watched_pill_gen: u64,
    /// Cached AniZip episode mapping for the currently playing anime (for episode title).
    pub(super) mapping: Option<(AnimeId, Option<Arc<AnimeMapping>>)>,
    /// Episode that already auto-docked into the Now Playing carousel at its ending (#414).
    ending_docked: Option<(AnimeId, u32)>,
}

impl PlayerPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        cx.observe(&state, |this, _, cx| {
            this.track_commit_pill(cx);
            cx.notify();
        })
        .detach();
        cx.subscribe(&state, |_, _, _: &PlaybackTick, cx| cx.notify())
            .detach();
        cx.subscribe(&state, |_, _, _: &VideoFrameTick, cx| cx.notify())
            .detach();
        Self {
            state,
            focus: cx.focus_handle(),
            last_activity: Instant::now(),
            activity_gen: 0,
            controls_hovered: false,
            tracks_open: false,
            seek_slot: Slot::default(),
            seek_drag: None,
            seek_hover: None,
            vol_slot: Slot::default(),
            vol_dragging: false,
            titlebar_drag: false,
            last_render_size: std::rc::Rc::new(std::cell::Cell::new((0, 0))),
            committed_seen: None,
            watched_pill_gen: 0,
            mapping: None,
            ending_docked: None,
        }
    }

    /// Called when the Shell expands `Page::NowPlaying` into full-window theater mode.
    pub fn opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.tracks_open = false;
        self.seek_drag = None;
        self.vol_dragging = false;
        self.bump_activity(cx);
    }

    /// Esc chain in theater mode (#408, #413): close Tracks menu -> exit OS fullscreen -> shrink
    /// into the Now Playing bar mini player on the previous page without restarting playback.
    pub fn handle_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.tracks_open {
            self.tracks_open = false;
            self.focus.focus(window, cx);
            cx.notify();
            return true;
        }
        if window.is_fullscreen() {
            window.toggle_fullscreen();
            self.bump_activity(cx);
            cx.notify();
            return true;
        }
        self.shrink_to_mini(cx);
        true
    }

    /// Dock smoothly from full-window theater down into the Now Playing carousel card.
    pub(super) fn dock_to_carousel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        self.tracks_open = false;
        self.seek_drag = None;
        self.vol_dragging = false;
        self.state
            .update(cx, |s, cx| s.set_builtin_theater(false, cx));
    }

    /// Shrink the built-in player into the bottom Now Playing bar on the previous page (#413).
    pub(super) fn shrink_to_mini(&mut self, cx: &mut Context<Self>) {
        self.tracks_open = false;
        self.seek_drag = None;
        self.vol_dragging = false;
        self.state.update(cx, |s, cx| {
            s.set_builtin_theater(false, cx);
            if s.builtin.active {
                s.leave_now_playing(cx);
            } else {
                s.stop_builtin_player(cx);
            }
        });
    }

    /// Q stops watching, leaves fullscreen if active, saves position and returns (#408).
    pub(super) fn stop_and_return(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        self.tracks_open = false;
        self.seek_drag = None;
        self.vol_dragging = false;
        self.state.update(cx, |s, cx| s.stop_builtin_player(cx));
    }

    /// Load AniZip episode mapping off the UI thread so the top bar shows episode titles.
    pub(super) fn ensure_mapping(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        if matches!(self.mapping, Some((shown, _)) if shown == id) {
            return;
        }
        self.mapping = Some((id, None));
        let sync = self.state.read(cx).services.sync.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move { sync.mapping(id).await });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(m))) = task.await {
                let _ = this.update(cx, |this, cx| {
                    if matches!(this.mapping, Some((shown, _)) if shown == id) {
                        this.mapping = Some((id, Some(Arc::new(m))));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// Record pointer or keyboard activity so controls stay visible for [`IDLE_HIDE`].
    pub(super) fn bump_activity(&mut self, cx: &mut Context<Self>) {
        self.last_activity = Instant::now();
        self.activity_gen += 1;
        let epoch = self.activity_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(IDLE_HIDE).await;
            let _ = this.update(cx, |this, cx| {
                if this.activity_gen == epoch {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Whether the top and bottom control bars should be visible right now.
    pub(super) fn controls_visible(&self, paused: bool) -> bool {
        paused
            || self.controls_hovered
            || self.tracks_open
            || self.seek_drag.is_some()
            || self.vol_dragging
            || self.last_activity.elapsed() < IDLE_HIDE
    }

    /// Start the auto-dismiss timer when an episode becomes watched (#410).
    fn track_commit_pill(&mut self, cx: &mut Context<Self>) {
        let s = self.state.read(cx);
        let committed_ep = (s.now.phase() == Phase::Committed && s.now.commit_undo.is_some())
            .then(|| s.now.recognized.as_ref().map(|r| r.number))
            .flatten();
        match (committed_ep, self.committed_seen) {
            (Some(ep), Some((seen_ep, _))) if ep == seen_ep => {}
            (Some(ep), _) => {
                self.committed_seen = Some((ep, Instant::now()));
                self.watched_pill_gen += 1;
                let epoch = self.watched_pill_gen;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(WATCHED_PILL_TTL).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.watched_pill_gen == epoch {
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            (None, _) => {
                self.committed_seen = None;
            }
        }
    }

    /// Whether the "Episode N watched" pill is still within its display window (#410).
    pub(super) fn show_committed_pill(&self) -> bool {
        self.committed_seen
            .is_some_and(|(_, at)| at.elapsed() < WATCHED_PILL_TTL)
    }

    pub(super) fn update_seek_from_point(
        &mut self,
        pos: Point<Pixels>,
        duration: f64,
        commit: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(bounds) = self.seek_slot.get() else {
            return;
        };
        let frac = crate::pages::slider::fraction(pos.x, bounds, 0.0);
        let secs = f64::from(frac) * duration.max(0.0);
        if commit {
            self.seek_drag = None;
            self.state.read(cx).seek_to(secs);
        } else {
            self.seek_drag = Some(SeekDrag { secs, duration });
        }
        cx.notify();
    }

    pub(super) fn on_seek_drag(
        &mut self,
        pos: Point<Pixels>,
        done: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.seek_drag.clone() else {
            return;
        };
        self.update_seek_from_point(pos, drag.duration, done, cx);
    }

    pub(super) fn update_volume_from_point(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(bounds) = self.vol_slot.get() else {
            return;
        };
        let frac = crate::pages::slider::fraction(pos.x, bounds, 0.0);
        let vol = f64::from(frac) * 100.0;
        self.state.update(cx, |s, cx| s.builtin_set_volume(vol, cx));
    }

    pub(super) fn on_vol_drag(
        &mut self,
        pos: Point<Pixels>,
        done: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_volume_from_point(pos, cx);
        if done {
            self.vol_dragging = false;
            cx.notify();
        }
    }

    fn on_stage_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        if let Some(drag) = self.seek_drag.clone() {
            if ev.pressed_button == Some(MouseButton::Left) {
                self.update_seek_from_point(ev.position, drag.duration, false, cx);
                return;
            }
            let secs = drag.secs;
            self.seek_drag = None;
            self.state.read(cx).seek_to(secs);
        }
        if self.vol_dragging {
            if ev.pressed_button == Some(MouseButton::Left) {
                self.update_volume_from_point(ev.position, cx);
                return;
            }
            self.vol_dragging = false;
        }
        let was_hidden = !self.controls_visible(self.state.read(cx).now.paused);
        self.bump_activity(cx);
        if was_hidden {
            cx.notify();
        }
    }
}

/// Format seconds as `m:ss` or `h:mm:ss`.
pub(super) fn format_clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Chapter title at `secs`, if any.
pub(super) fn chapter_at(chapters: &[seiton_player::Chapter], secs: f64) -> Option<&str> {
    chapters
        .iter()
        .rev()
        .find(|c| c.time <= secs + 0.05)
        .map(|c| c.title.as_str())
        .filter(|s| !s.is_empty())
}

impl Render for PlayerPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let (
            frame,
            frame_dims,
            paused,
            at_end,
            position,
            duration,
            volume,
            muted,
            tracks,
            chapters,
            handle,
            stream_segments,
            buffering_info,
            recognized_key,
        ) = {
            let s = self.state.read(cx);
            let (pos, dur) = s.now.position.unwrap_or((0.0, 0.0));
            let frame = s.builtin.surface.frame();
            let segments = s
                .builtin
                .stream
                .as_ref()
                .map(|st| st.stats.segments.clone())
                .unwrap_or_default();
            let buffering = frame
                .is_none()
                .then(|| {
                    s.builtin
                        .stream
                        .as_ref()
                        .map(|st| {
                            (
                                st.anime_id,
                                st.episode,
                                st.release_name.clone(),
                                st.stats.speed_bps,
                                st.stats.live_peers,
                            )
                        })
                        .or_else(|| {
                            s.builtin
                                .pending_stream
                                .as_ref()
                                .map(|p| (p.anime_id, p.episode, p.release_name.clone(), 0, 0))
                        })
                })
                .flatten();
            let rec_key = s.now.recognized.as_ref().map(|r| (r.anime_id, r.number));
            (
                frame,
                s.builtin.surface.dims(),
                s.now.paused,
                s.now.at_end,
                pos,
                dur,
                s.builtin.volume,
                s.builtin.muted,
                s.builtin.tracks.clone(),
                s.builtin.chapters.clone(),
                s.builtin.handle(),
                segments,
                buffering,
                rec_key,
            )
        };
        let skip_seg = seiton_player::active_skip(&chapters, position, duration);
        // If a post-credits scene follows the ending, stay in theater while "Skip ending" is
        // offered; otherwise animate smoothly down into the Now Playing carousel when the ending
        // starts so the user sees the episode strip & next-episode controls (#414).
        let ending_has_post_credits = matches!(
            skip_seg,
            Some(seg) if seg.kind == seiton_player::SkipKind::Ending && seg.end < duration - 1.5
        );
        if let Some((id, ep)) = recognized_key
            && let Some(trigger) = seiton_player::next_episode_prompt_at(&chapters, duration)
        {
            if position < (trigger - 2.0).max(0.0) && self.ending_docked == Some((id, ep)) {
                self.ending_docked = None;
            }
            if (at_end || (!ending_has_post_credits && position >= trigger))
                && self.ending_docked != Some((id, ep))
                && self.seek_drag.is_none()
            {
                self.ending_docked = Some((id, ep));
                if window.is_fullscreen() {
                    window.toggle_fullscreen();
                }
                let state = self.state.clone();
                cx.defer(move |cx| {
                    state.update(cx, |s, cx| s.set_builtin_theater(false, cx));
                });
            }
        }
        let show_controls = self.controls_visible(paused || buffering_info.is_some());
        let fullscreen = window.is_fullscreen();

        let last_size = self.last_render_size.clone();
        let video = video_view(frame, frame_dims, 0.0, move |w, h| {
            if last_size.get() != (w, h) {
                last_size.set((w, h));
                if let Some(handle) = &handle {
                    handle.send(seiton_player::EmbeddedCommand::SetRenderSize {
                        width: w,
                        height: h,
                    });
                }
            }
        });

        let top_bar = show_controls.then(|| self.render_top_bar(&theme, fullscreen, window, cx));
        let bottom_bar = show_controls.then(|| {
            self.render_bottom_bar(
                &theme,
                paused,
                position,
                duration,
                volume,
                muted,
                &chapters,
                &stream_segments,
                fullscreen,
                cx,
            )
        });
        let buffering_overlay = buffering_info.map(|(anime_id, episode, release, speed, peers)| {
            self.render_buffering(&theme, anime_id, episode, release, speed, peers, cx)
        });
        let tracks_popover = self
            .tracks_open
            .then(|| self.render_tracks_menu(&theme, &tracks, cx));
        let watched_pill = self.render_watched_pill(&theme, cx);
        let skip_button = (!self.tracks_open)
            .then(|| {
                self.render_skip_button(&theme, position, duration, &chapters, show_controls, cx)
            })
            .flatten();

        div()
            .id("player-stage")
            .key_context(PLAYER_CONTEXT)
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(black())
            .overflow_hidden()
            .on_action(cx.listener(|this, _: &PlayerTogglePause, _, cx| {
                this.state.read(cx).builtin_toggle_pause();
                this.bump_activity(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &PlayerSeekBack, _, cx| {
                this.state.read(cx).builtin_seek_relative(-SEEK_STEP);
                this.bump_activity(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &PlayerSeekForward, _, cx| {
                this.state.read(cx).builtin_seek_relative(SEEK_STEP);
                this.bump_activity(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &PlayerVolumeUp, _, cx| {
                let next = this.state.read(cx).builtin.volume + VOLUME_STEP;
                this.state
                    .update(cx, |s, cx| s.builtin_set_volume(next, cx));
                this.bump_activity(cx);
            }))
            .on_action(cx.listener(|this, _: &PlayerVolumeDown, _, cx| {
                let next = this.state.read(cx).builtin.volume - VOLUME_STEP;
                this.state
                    .update(cx, |s, cx| s.builtin_set_volume(next, cx));
                this.bump_activity(cx);
            }))
            .on_action(cx.listener(|this, _: &PlayerToggleMute, _, cx| {
                this.state.update(cx, |s, cx| s.builtin_toggle_mute(cx));
                this.bump_activity(cx);
            }))
            .on_action(cx.listener(|this, _: &PlayerToggleFullscreen, window, cx| {
                window.toggle_fullscreen();
                this.bump_activity(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &PlayerStop, window, cx| {
                this.stop_and_return(window, cx);
            }))
            .on_mouse_move(cx.listener(|this, ev, _, cx| this.on_stage_move(ev, cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseUpEvent, _, cx| {
                    if let Some(drag) = this.seek_drag.clone() {
                        this.update_seek_from_point(ev.position, drag.duration, true, cx);
                    }
                    this.vol_dragging = false;
                    this.titlebar_drag = false;
                }),
            )
            // Video surface click: dismiss tracks menu, single-click play/pause, double-click fullscreen.
            .child(
                div()
                    .id("player-video-hit")
                    .size_full()
                    .child(video)
                    .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                        this.focus.focus(window, cx);
                        this.bump_activity(cx);
                        if this.tracks_open {
                            this.tracks_open = false;
                            cx.notify();
                            return;
                        }
                        if ev.click_count() == 2 {
                            window.toggle_fullscreen();
                            cx.notify();
                        } else {
                            this.state.read(cx).builtin_toggle_pause();
                        }
                    })),
            )
            .children(buffering_overlay)
            .children(top_bar)
            .children(watched_pill)
            .children(skip_button)
            .children(bottom_bar)
            .children(tracks_popover)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_player::Chapter;

    #[test]
    fn clock_formats_minutes_and_hours() {
        assert_eq!(format_clock(0.0), "0:00");
        assert_eq!(format_clock(65.4), "1:05");
        assert_eq!(format_clock(3661.0), "1:01:01");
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
