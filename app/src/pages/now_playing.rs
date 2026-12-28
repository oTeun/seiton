//! Now Playing page (NAV-12): what mpv is playing, in the anime page's visual language. A
//! hero with the blurred cover, poster, episode and playback (the update point marked on the
//! bar), a panel with the list update it will cause and its actions, and candidates when the
//! media was not recognized (NP-12). The bar under the content stays the compact view.
//!
//! The page is its own view (#299): it asks the [`Shell`] for app-wide things (the anime page,
//! the search, off-list anime) through [`NowPlayingEvent`]s.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, ImageSource, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, MouseUpEvent, ObjectFit, ParentElement as _, Pixels,
    Point, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Window, div, img, linear_color_stop, linear_gradient,
    prelude::FluentBuilder as _, px,
};
use seiton_core::format::{format_name, list_status_name};
use seiton_core::{Anime, AnimeId};
use seiton_mapping::AnimeMapping;
use seiton_player::{DenyReason, Phase};
use seiton_store::QueueItem;
use seiton_ui::button::{btn_ghost, btn_primary, icon_button};
use seiton_ui::cut_text::cut_text;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::focus;
use seiton_ui::frost::faded_out;
use seiton_ui::hover::wash_layer;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, ink, layout};
use seiton_ui::typography::{MONO_FONT, ui_size};

use super::anime_item::{Collections, ItemHost};
use super::cards::CardHost as _;
use super::play_menu::Confidence;
use super::section_title;
use super::slider::{Slot, drag_tracker, fraction};
use crate::playing::{ClosedMedia, Recognized};
use crate::shell::{ContextMenu, Shell};
use crate::state::AppState;

/// How many matcher candidates the page lists (NP-12).
const CANDIDATES: usize = 10;
/// Poster width of the hero (the largest size posters are decoded at).
const POSTER_W: f32 = crate::posters::MAX_POSTER_W;
/// Height of the blurred cover behind the hero.
const WASH_H: f32 = 250.0;
/// Width of the list update panel.
const PANEL_W: f32 = 320.0;
/// Side margin of the page.
const PAGE_PAD: f32 = layout::PAGE_GUTTER;
/// Cover width in the candidate rows.
const THUMB_W: f32 = 30.0;
/// Diameter of the playback bar's seek knob.
const SEEK_KNOB: f32 = 14.0;
/// Step for the back/forward skip buttons, in seconds.
const SEEK_STEP_SECS: f64 = 10.0;
/// Maximum time to hold an optimistic seek target if mpv does not answer.
const PENDING_SEEK_TIMEOUT: Duration = Duration::from_secs(2);
/// Side transport buttons (prev/next episode, back/forward 10 s).
const CTRL_SIDE: f32 = 32.0;
/// Central play/pause button (largest in the row).
const CTRL_PLAY: f32 = 38.0;

/// Episode numbers before and after the playing file. For a double episode like 5–6,
/// previous is 4 (before the first) and next is 7 (after the last).
fn neighbor_episodes(
    numbers: &[u32],
    fallback: u32,
    total: Option<u32>,
) -> (Option<u32>, Option<u32>) {
    let first = numbers
        .iter()
        .copied()
        .filter(|&n| n > 0)
        .min()
        .or_else(|| (fallback > 0).then_some(fallback));
    let last = numbers
        .iter()
        .copied()
        .filter(|&n| n > 0)
        .max()
        .or_else(|| (fallback > 0).then_some(fallback));
    let prev = first.filter(|&n| n > 1).map(|n| n - 1);
    let next = last
        .and_then(|n| n.checked_add(1))
        .filter(|&n| total.is_none_or(|t| n <= t));
    (prev, next)
}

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

type MediaKey = Option<(Option<String>, Option<String>)>;

/// Active drag on the playback seek bar.
#[derive(Clone, Debug)]
struct SeekDrag {
    media: MediaKey,
    secs: f64,
    duration: f64,
}

/// Last seek sent to mpv, held until mpv catches up so the bar does not snap back.
#[derive(Clone, Debug)]
struct PendingSeek {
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

/// Plain-language session phase.
pub fn phase_text(phase: Phase) -> String {
    match phase {
        Phase::Idle => "Waiting".into(),
        Phase::Watching { percent } => format!("Updates at {percent}% watched"),
        Phase::Confirming { .. } => "Skips ahead \u{2014} confirm update".into(),
        Phase::Committed => "List updated".into(),
        Phase::Cancelled => "Update cancelled".into(),
        Phase::Denied(r) => match r {
            DenyReason::AlreadyWatched => "Already watched",
            DenyReason::InvalidEpisode => "Not a numbered episode",
            DenyReason::OutsideLibrary => "Outside library folders",
            DenyReason::SkipsAhead => "Skips ahead",
        }
        .into(),
    }
}

/// `m:ss`, or `h:mm:ss` from an hour.
pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// The episodes an update to `to` marks watched on the way, from `progress`: "Episode 12",
/// "Episodes 12 and 13", "Episodes 12 to 15". `None` when nothing is skipped.
pub fn skipped_text(progress: u32, to: u32) -> Option<String> {
    let (first, last) = (progress + 1, to.checked_sub(1)?);
    match last.checked_sub(first)? {
        0 => Some(format!("Also marks episode {first} watched.")),
        1 => Some(format!("Also marks episodes {first} and {last} watched.")),
        _ => Some(format!(
            "Also marks episodes {first}\u{2013}{last} watched."
        )),
    }
}

/// What the page shows, read from the state once per frame.
struct Playing {
    /// mpv still has the file open (the session can outlive it, #120).
    open: bool,
    paused: bool,
    phase: Phase,
    recognized: Option<Recognized>,
    unrecognized: bool,
    position: Option<(f64, f64)>,
    media: MediaKey,
    /// File name, else mpv's media title.
    name: String,
    /// The episodes in the file.
    numbers: Vec<u32>,
    /// The file that closed, while the page shows that instead of what mpv plays.
    closed: Option<ClosedMedia>,
}

/// What Now Playing asks of the [`Shell`] (#299). Emitted rather than called, so the page
/// never updates the Shell while the Shell is updating it.
#[derive(Clone, Debug)]
pub enum NowPlayingEvent {
    /// Open the anime page.
    OpenDetails(AnimeId),
    /// Open the anime context menu.
    OpenMenu(ContextMenu),
    /// Search AniList for the unrecognized media.
    SearchForMore,
    /// A candidate was picked: the bar's own picker closes (NP-12).
    Picked,
    /// Read these off-list anime into `AppState` (#125).
    WantAnime(Vec<AnimeId>),
}

/// The Now Playing page as its own view (#299, like Torrents in #126).
pub struct NowPlayingPage {
    state: Entity<AppState>,
    /// The Shell's page scroll, shared so its Back/Forward scroll restore (UX.md N3) covers
    /// this page.
    scroll: ScrollHandle,
    /// AniZip episode titles of the anime playing (`None` while loading or when there is no
    /// mapping).
    mapping: Option<(AnimeId, Option<Arc<AnimeMapping>>)>,
    /// For the shared item helpers; a plain page never has a selection.
    items: Collections,
    /// The anime whose context menu the Shell shows, as it last handed it over.
    menu_anime: Option<AnimeId>,
    /// Bounds of the playback seek bar, recorded on paint.
    seek_slot: Slot,
    /// Active drag on the playback seek bar.
    seek_drag: Option<SeekDrag>,
    /// Last seek sent to mpv, held until mpv reports the new position.
    pending_seek: Option<PendingSeek>,
}

impl EventEmitter<NowPlayingEvent> for NowPlayingPage {}

impl ItemHost for NowPlayingPage {
    fn app_state(&self) -> &Entity<AppState> {
        &self.state
    }

    fn items(&self) -> &Collections {
        &self.items
    }

    fn items_mut(&mut self) -> &mut Collections {
        &mut self.items
    }

    /// The menu's item is the Shell's; nothing here is focused by the keyboard.
    fn focused_item(&self) -> Option<AnimeId> {
        None
    }

    fn set_focused_item(&mut self, _: Option<AnimeId>) {}

    fn menu_anime(&self) -> Option<AnimeId> {
        self.menu_anime
    }

    fn previews_blocked(&self) -> bool {
        self.menu_anime.is_some()
    }

    fn find_anime(&self, id: AnimeId, cx: &App) -> Option<Anime> {
        self.state.read(cx).anime(id).cloned()
    }

    fn open_item(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        self.open_details(id, cx);
    }

    fn open_item_menu(&mut self, menu: ContextMenu, cx: &mut Context<Self>) {
        cx.emit(NowPlayingEvent::OpenMenu(menu));
    }
}

impl Render for NowPlayingPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.page(cx)
    }
}

impl Shell {
    /// Now Playing, cached: it draws again only when notified or when what
    /// [`NowPlayingPage::sync_from_shell`] hands over changed.
    pub(super) fn now_playing_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let menu = self.menu.as_ref().map(|m| m.anime);
        self.now_playing
            .update(cx, |p, cx| p.sync_from_shell(menu, cx));
        self.now_playing
            .clone()
            .cached(gpui::StyleRefinement::default().size_full())
            .into_any_element()
    }

    /// Requests from Now Playing (#299).
    pub(crate) fn on_now_playing_event(
        &mut self,
        ev: &NowPlayingEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            NowPlayingEvent::OpenDetails(id) => self.open_details(*id, cx),
            NowPlayingEvent::OpenMenu(menu) => self.open_menu(menu.clone(), cx),
            NowPlayingEvent::SearchForMore => self.search_for_unrecognized(window, cx),
            NowPlayingEvent::Picked => {
                self.pages.play.candidates_open = false;
                cx.notify();
            }
            // Not a redraw: the page draws again when `AppState` has them.
            NowPlayingEvent::WantAnime(ids) => self.want_anime(ids.iter().copied(), cx),
        }
    }

    /// NP-12: search AniList for the media that was not recognized (the bar and the page).
    pub(crate) fn search_for_unrecognized(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(q) = self.state.read(cx).unrecognized_query() {
            self.search_for(q, false, window, cx);
        }
    }
}

impl NowPlayingPage {
    pub fn new(state: Entity<AppState>, scroll: ScrollHandle, cx: &mut Context<Self>) -> Self {
        // The session, the list, posters and the player live in `AppState`; 1 Hz clock ticks
        // arrive via `PlaybackTick` so other pages stay untouched.
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&state, |_, _, _: &crate::playing::PlaybackTick, cx| {
            cx.notify()
        })
        .detach();
        Self {
            state,
            scroll,
            mapping: None,
            items: Collections::default(),
            menu_anime: None,
            seek_slot: Slot::default(),
            seek_drag: None,
            pending_seek: None,
        }
    }

    /// What the page reads from the Shell, set by the Shell before it draws the page. The
    /// page draws again only when it changed.
    fn sync_from_shell(&mut self, menu_anime: Option<AnimeId>, cx: &mut Context<Self>) {
        if self.menu_anime != menu_anime {
            self.menu_anime = menu_anime;
            cx.notify();
        }
    }

    fn open_details(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        cx.emit(NowPlayingEvent::OpenDetails(id));
    }

    /// Ask for the off-list anime among `ids` that were not read yet (#125).
    fn want_anime(&self, ids: impl IntoIterator<Item = AnimeId>, cx: &mut Context<Self>) {
        let missing = self.state.read(cx).unknown_anime(ids);
        if !missing.is_empty() {
            cx.emit(NowPlayingEvent::WantAnime(missing));
        }
    }

    /// The whole page; drawn without the usual title header, like the anime page.
    fn page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let state = self.state.read(cx);
        let now = &state.now;
        // Nothing plays, or something that is no episode (an ignored file).
        let closed = now
            .closed
            .clone()
            .filter(|_| now.media.is_none() || !now.is_active());
        let media = now.media.clone().filter(|_| closed.is_none());
        let shown = closed.as_ref().map(|c| c.media.clone());
        let (path, media_title) = shown.or_else(|| media.clone()).unwrap_or((None, None));
        let name = path
            .as_deref()
            .and_then(|p| std::path::Path::new(p).file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .or(media_title)
            .unwrap_or_default();
        let p = Playing {
            open: media.is_some(),
            paused: now.paused,
            phase: now.phase(),
            recognized: match &closed {
                Some(c) => c.recognized.clone(),
                None => now.recognized.clone(),
            },
            unrecognized: match &closed {
                Some(c) => c.recognized.is_none(),
                None => now.unrecognized.is_some(),
            },
            position: now.position,
            media,
            name,
            numbers: match (&closed, now.session.episode()) {
                (Some(c), _) => c.numbers.clone(),
                (None, Some(e)) => e.numbers.clone(),
                (None, None) => Vec::new(),
            },
            closed,
        };
        if self.seek_drag.as_ref().is_some_and(|d| d.media != p.media) {
            self.seek_drag = None;
        }
        if self
            .pending_seek
            .as_ref()
            .is_some_and(|s| s.active(&p.media, p.position, Instant::now()).is_none())
        {
            self.pending_seek = None;
        }

        if p.recognized.is_none() && !p.unrecognized {
            return div().into_any_element();
        }
        let hero = match p.recognized.clone() {
            Some(r) => self.np_hero(&theme, &p, &r, cx),
            None => self.np_unrecognized_hero(&theme, &p, cx),
        };
        let content = div()
            .flex()
            .flex_col()
            .child(hero)
            .when(p.unrecognized && p.open, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(layout::SPACE_2XL))
                        .px(px(PAGE_PAD))
                        .pt(px(layout::SPACE_2XL))
                        .pb(px(layout::SPACE_2XL))
                        .child(self.np_candidates(&theme, cx)),
                )
            });
        seiton_ui::scroll::scroll_column("np-scroll", &self.scroll, content).into_any_element()
    }

    /// Poster, title, episode and playback, with the list update panel on the right.
    fn np_hero(
        &mut self,
        theme: &Theme,
        p: &Playing,
        r: &Recognized,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = r.anime_id;
        self.want_anime([id], cx);
        let anime = self.state.read(cx).anime(id).cloned();
        let source = anime
            .as_ref()
            .and_then(|a| crate::posters::poster_for(&self.state, a, cx));
        let wash = anime.as_ref().and_then(|a| self.np_cover_wash(a, cx));
        let episode_title = self.np_episode_title(id, r.number, &p.name, cx);
        // The update point is only a place on the bar in percent mode (NP-09).
        let marker = match p.phase {
            Phase::Watching { percent } => Some(percent),
            _ => None,
        };
        let total = r.total.map_or("?".to_string(), |t| t.to_string());

        // #109: the shared click rules (open, right-click menu) and hover preview.
        let poster_el = div()
            .id("np-page-poster")
            .flex_none()
            .rounded(px(layout::PANEL_RADIUS))
            .shadow_lg()
            .child(poster(
                theme,
                ("np-page-poster-img", id.0 as usize),
                source,
                POSTER_W,
            ));
        let poster_el = Self::item_events(
            seiton_ui::anime::with_preview(poster_el, Some(self.preview_fn(id, cx))),
            id,
            super::anime_item::ItemScope::Plain,
            cx,
        );
        let (prev_ep, next_ep) = {
            let state = self.state.read(cx);
            let (prev_cand, next_cand) = neighbor_episodes(&p.numbers, r.number, r.total);
            let has = |ep| {
                state
                    .library()
                    .is_some_and(|l| l.find_episode(id, ep).is_some())
            };
            (
                prev_cand.filter(|&ep| has(ep)).map(|ep| (id, ep)),
                next_cand.filter(|&ep| has(ep)).map(|ep| (id, ep)),
            )
        };
        let ident = ident_column()
            .child(live_line(theme, p.open, p.paused))
            .child(
                div()
                    .id("np-page-title")
                    .cursor_pointer()
                    .text_size(ui_size(layout::TEXT_PAGE_TITLE + 6.0))
                    .line_height(ui_size(32.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(r.title.clone())
                    .on_click(cx.listener(move |this, _, _, cx| this.open_details(id, cx))),
            )
            .child(episode_line(theme, r.number, &total, episode_title))
            .children(self.np_playback_controls(theme, p, marker, prev_ep, next_ep, cx));
        // Closed with nothing left to decide or undo: there is no update to show.
        let panel =
            (p.open || p.phase != Phase::Idle).then(|| self.np_update_panel(theme, p, r, cx));
        hero_frame(theme, wash, poster_el.into_any_element(), ident, panel)
    }

    /// The hero for media that was not recognized: the file name and how to pick the anime.
    fn np_unrecognized_hero(&mut self, theme: &Theme, p: &Playing, cx: &mut Context<Self>) -> Div {
        let placeholder = div()
            .flex_none()
            .w(px(POSTER_W))
            .h(px(POSTER_W * 1.5))
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border_strong)
            .bg(ink(0.04))
            .flex()
            .items_center()
            .justify_center()
            .child(
                icon(Icon::Search)
                    .size(px(28.0))
                    .text_color(theme.text_faint),
            );
        let ident = ident_column()
            .child(live_line(theme, p.open, p.paused))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_PAGE_TITLE + 6.0))
                    .line_height(ui_size(32.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Not recognized"),
            )
            .child(
                div()
                    .font_family(MONO_FONT)
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(p.name.clone())),
            )
            .children(self.np_playback_controls(theme, p, None, None, None, cx));
        // An anime can only be picked for the file mpv has open (MEDIA-04).
        let panel = p.open.then(|| {
            panel_frame(theme)
                .child(panel_head(theme, "Which anime is this?", None))
                .child(
                    div().flex().flex_row().child(
                        outline(theme, "Search AniList")
                            .id("np-page-search-more")
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(NowPlayingEvent::SearchForMore);
                            })),
                    ),
                )
        });
        hero_frame(theme, None, placeholder.into_any_element(), ident, panel)
    }

    /// What to do after mpv closed: go on with the file that was stopped halfway, or with the next
    /// episode in the library. `None` when there is neither.
    fn np_closed_buttons(
        &self,
        theme: &Theme,
        closed: &ClosedMedia,
        next: Option<(AnimeId, u32)>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let resume = (!closed.watched && closed.file().is_some()).then(|| {
            btn_primary(theme, "Resume")
                .id("np-page-resume")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, cx| s.resume_closed(cx));
                }))
        });
        let next = next.map(|(id, ep)| {
            let label = "Next episode";
            let button = if resume.is_some() {
                outline(theme, label)
            } else {
                btn_primary(theme, label)
            };
            button
                .id("np-page-next-episode")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |s, cx| s.play_episode(id, ep, cx));
                }))
        });
        (resume.is_some() || next.is_some()).then(|| button_row().children(resume).children(next))
    }

    /// Playback seek bar and transport controls while mpv has the file open; the buttons of
    /// [`Self::np_closed_buttons`] once it closed.
    fn np_playback_controls(
        &self,
        theme: &Theme,
        p: &Playing,
        marker: Option<u8>,
        prev: Option<(AnimeId, u32)>,
        next: Option<(AnimeId, u32)>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !p.open {
            return self.np_closed_buttons(theme, p.closed.as_ref()?, next, cx);
        }

        let bar = p
            .position
            .filter(|(_, d)| *d > 0.0)
            .map(|(t, d)| self.np_seek_bar(theme, p, t, d, marker, cx));
        let can_seek = p.position.is_some_and(|(_, d)| d > 0.0);
        let controls = self.np_transport_row(theme, p.paused, can_seek, prev, next, cx);
        Some(
            div()
                .max_w(px(620.0))
                .flex()
                .flex_col()
                .gap(px(layout::SPACE_SM))
                .children(bar)
                .child(controls),
        )
    }

    /// Interactive playback bar: taller hit area, hover knob, drag time pill, and the update
    /// point marker (NP-09).
    fn np_seek_bar(
        &self,
        theme: &Theme,
        p: &Playing,
        t: f64,
        d: f64,
        marker: Option<u8>,
        cx: &mut Context<Self>,
    ) -> Div {
        let drag_secs = self.seek_drag.as_ref().map(|drag| drag.secs);
        let dragging = drag_secs.is_some();
        let pending_secs = self
            .pending_seek
            .as_ref()
            .and_then(|s| s.active(&p.media, p.position, Instant::now()));
        let shown = drag_secs.or(pending_secs).unwrap_or(t);
        let ratio = (shown / d).clamp(0.0, 1.0) as f32;

        let track = div()
            .relative()
            .w_full()
            .h(px(6.0))
            .rounded_full()
            .bg(ink(0.10))
            .child(
                div()
                    .h_full()
                    .w(gpui::relative(ratio))
                    .rounded_full()
                    .bg(theme.solid),
            )
            .when_some(marker, |el, percent| {
                el.child(
                    div()
                        .absolute()
                        .top(px(-5.0))
                        .left(gpui::relative(percent.min(100) as f32 / 100.0))
                        .w(px(2.0))
                        .h(px(16.0))
                        .rounded(px(1.0))
                        .bg(theme.accent),
                )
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
                    .left(gpui::relative(ratio))
                    .size(px(SEEK_KNOB))
                    .flex_none()
                    .rounded_full()
                    .bg(theme.solid)
                    .shadow_sm()
                    .opacity(if dragging { 1.0 } else { 0.0 })
                    .group_hover("np-seek", |s| s.opacity(1.0)),
            );

        let hit = div()
            .id("np-seek-bar")
            .group("np-seek")
            .relative()
            .w_full()
            .h(px(24.0))
            .flex()
            .items_center()
            .cursor_pointer()
            .child(track)
            .child(drag_tracker(
                self.seek_slot.clone(),
                dragging,
                cx.entity().downgrade(),
                NowPlayingPage::seek_moved,
            ))
            .child(knob)
            .when_some(drag_secs, |el, secs| {
                let label = clock(secs);
                let bar_w = self
                    .seek_slot
                    .get()
                    .map_or(0.0, |b| f32::from(b.size.width));
                let left = drag_pill_left(ratio, bar_w, SEEK_KNOB, label.len());
                el.child(
                    div()
                        .absolute()
                        .top(px(-24.0))
                        .left(px(left))
                        .px(px(layout::SPACE_XS_SM))
                        .py(px(layout::SPACE_2XS))
                        .rounded(px(layout::CONTROL_RADIUS))
                        .border_1()
                        .border_color(theme.border_strong)
                        .bg(theme.surface_raised)
                        .shadow_md()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text)
                        .font_features(seiton_ui::typography::tabular())
                        .whitespace_nowrap()
                        .child(label),
                )
            })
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
            );

        div()
            .flex()
            .flex_col()
            .gap(px(layout::SPACE_2XS))
            .child(hit)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .font_features(seiton_ui::typography::tabular())
                    .child(clock(shown))
                    .child(clock(d)),
            )
    }

    /// One row of player controls: previous episode, back 10 s, play/pause (largest), forward
    /// 10 s, next episode, and at the far right the one that closes mpv. Missing prev/next leave an
    /// empty slot so the other buttons stay put.
    fn np_transport_row(
        &self,
        theme: &Theme,
        paused: bool,
        can_seek: bool,
        prev: Option<(AnimeId, u32)>,
        next: Option<(AnimeId, u32)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let ep_slot =
            |id: &'static str, glyph: Icon, tip: &'static str, target: Option<(AnimeId, u32)>| {
                let btn = target.map(|(anime_id, ep)| {
                    icon_button(theme, glyph, true)
                        .size(px(CTRL_SIDE))
                        .id(id)
                        .tooltip(text_tooltip(tip))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state
                                .update(cx, |s, cx| s.play_episode(anime_id, ep, cx))
                        }))
                });
                div()
                    .size(px(CTRL_SIDE))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(btn)
            };

        let back_btn = icon_button(theme, Icon::SeekBack, can_seek)
            .size(px(CTRL_SIDE))
            .id("np-page-back-10")
            .tooltip(text_tooltip("Back 10s"))
            .when(can_seek, |el| {
                el.on_click(cx.listener(|this, _, _, cx| this.step_seek(-SEEK_STEP_SECS, cx)))
            });

        let want_paused = !paused;
        let play_pause = focus::control(div(), theme)
            .relative()
            .id("np-page-play-pause")
            .size(px(CTRL_PLAY))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(theme.solid)
            .text_color(theme.on_solid)
            .cursor_pointer()
            .occlude()
            .child(wash_layer(
                "np-pp-wash",
                theme.on_solid.opacity(0.10),
                theme.on_solid.opacity(0.18),
                CTRL_PLAY / 2.0,
            ))
            .child(icon(if paused { Icon::Play } else { Icon::Pause }).size(px(18.0)))
            .tooltip(text_tooltip(if paused { "Play" } else { "Pause" }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.read(cx).set_paused(want_paused);
            }));

        let fwd_btn = icon_button(theme, Icon::SeekForward, can_seek)
            .size(px(CTRL_SIDE))
            .id("np-page-fwd-10")
            .tooltip(text_tooltip("Forward 10s"))
            .when(can_seek, |el| {
                el.on_click(cx.listener(|this, _, _, cx| this.step_seek(SEEK_STEP_SECS, cx)))
            });

        let close = icon_button(theme, Icon::Close, true)
            .size(px(CTRL_SIDE))
            .id("np-page-close-player")
            .tooltip(text_tooltip("Close player"))
            .on_click(cx.listener(|this, _, _, cx| this.state.read(cx).close_player()));

        // Equal sides keep the five controls centred under the bar.
        div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_SM))
            .child(div().flex_1())
            .child(ep_slot(
                "np-page-prev-ep",
                Icon::SkipPrevious,
                "Previous episode",
                prev,
            ))
            .child(back_btn)
            .child(play_pause)
            .child(fwd_btn)
            .child(ep_slot(
                "np-page-next-ep",
                Icon::SkipNext,
                "Next episode",
                next,
            ))
            .child(div().flex_1().flex().justify_end().child(close))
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

    /// The list update this episode causes (NP-02/05): the change, when it happens and the
    /// actions; after it, the sync state and the next episode in the library.
    fn np_update_panel(
        &mut self,
        theme: &Theme,
        p: &Playing,
        r: &Recognized,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = r.anime_id;
        let n = r.number;
        let row = self.state.read(cx).row(id).cloned();
        let total = r.total.map_or("?".to_string(), |t| t.to_string());
        let progress = row.as_ref().map(|row| row.entry.progress);
        // NP-10: the status this episode moves the entry to, when it changes.
        let new_status = row.as_ref().and_then(|row| {
            let e = seiton_core::edit::entry_with_episode_watched(
                &row.anime,
                Some(&row.entry),
                n,
                AppState::today(),
            );
            (e.status != row.entry.status).then(|| list_status_name(e.status))
        });
        let stays = match progress {
            Some(at) => format!("Progress: {at} / {total}"),
            None => "Not on your list".to_string(),
        };

        let panel = panel_frame(theme);
        match p.phase {
            Phase::Watching { .. } => panel
                .child(panel_head(theme, "List update", None))
                .child(change_line(theme, progress, n, &total, new_status))
                .child(when_line(theme, Icon::History, phase_text(p.phase)))
                .child(
                    button_row()
                        .child(
                            btn_primary(theme, "Update now")
                                .flex_1()
                                .id("np-page-update")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |s, cx| s.accept_update(cx))
                                })),
                        )
                        .child(btn_ghost(theme, "Cancel").id("np-page-cancel").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.cancel_update(cx))
                            }),
                        )),
                ),
            Phase::Confirming { .. } => {
                // A question for the user, not a warning (NP-03).
                let detail = progress.and_then(|at| skipped_text(at, n));
                panel
                    .child(panel_head(theme, "List update", None))
                    .child(change_line(theme, progress, n, &total, new_status))
                    .child(ask_box(theme, "Skips ahead".to_string(), detail))
                    .child(
                        button_row()
                            .child(
                                btn_primary(theme, format!("Update to {n}"))
                                    .flex_1()
                                    .id("np-page-confirm")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.state.update(cx, |s, cx| s.accept_update(cx))
                                    })),
                            )
                            .child(btn_ghost(theme, "Cancel").id("np-page-ignore").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |s, cx| s.cancel_update(cx))
                                }),
                            )),
                    )
            }
            Phase::Committed => {
                let (queued, can_undo) = {
                    let state = self.state.read(cx);
                    (
                        state.queue_item(id).cloned(),
                        state.now.commit_undo.is_some(),
                    )
                };
                let status = row.as_ref().map(|row| {
                    format!(
                        "{} · {} / {total}",
                        list_status_name(row.entry.status),
                        row.entry.progress
                    )
                });
                panel
                    .child(panel_head(
                        theme,
                        "List update",
                        // Signed out there is nothing to be in sync with.
                        (queued.is_some() || self.state.read(cx).viewer.is_some())
                            .then(|| sync_chip(theme, queued.as_ref())),
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(layout::SPACE_SM))
                            .text_size(ui_size(layout::TEXT_TITLE))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(icon(Icon::Check).size(px(16.0)).text_color(theme.success))
                            .child(format!("Updated to episode {n}")),
                    )
                    .children(status.map(|s| quiet(theme, s)))
                    .when(can_undo, |el| {
                        el.child(
                            button_row().child(outline(theme, "Undo").id("np-page-undo").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |s, cx| s.undo_commit(cx))
                                }),
                            )),
                        )
                    })
            }
            // Cancelled from here or the now bar: still possible to update.
            Phase::Cancelled => panel
                .child(panel_head(theme, "List update", None))
                .child(when_line(
                    theme,
                    Icon::Close,
                    "Update cancelled".to_string(),
                ))
                .child(quiet(theme, stays))
                .child(
                    button_row().child(
                        outline(theme, format!("Update to {n}"))
                            .id("np-page-update-late")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.accept_update(cx))
                            })),
                    ),
                ),
            Phase::Denied(reason) => panel
                .child(panel_head(theme, "List update", None))
                .child(when_line(
                    theme,
                    if reason == DenyReason::AlreadyWatched {
                        Icon::Check
                    } else {
                        Icon::Info
                    },
                    phase_text(p.phase),
                ))
                .child(quiet(theme, stays)),
            Phase::Idle => panel
                .child(panel_head(theme, "List update", None))
                .child(quiet(theme, "Waiting")),
        }
    }

    /// NP-12: matcher candidates with their cover, list state and confidence.
    fn np_candidates(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let candidates = self
            .state
            .update(cx, |s, _| s.unrecognized_candidates(CANDIDATES));
        let mut list = div()
            .flex()
            .flex_col()
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .overflow_hidden();
        if candidates.is_empty() {
            list = list.child(
                div()
                    .px(px(14.0))
                    .py(px(14.0))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child("No close matches in your list."),
            );
        }
        self.want_anime(candidates.iter().map(|c| c.0), cx);
        for (i, (id, title, score)) in candidates.into_iter().enumerate() {
            let (anime, caption) = {
                let state = self.state.read(cx);
                match state.row(id) {
                    Some(row) => {
                        let total = row
                            .anime
                            .total_episodes()
                            .map_or("?".to_string(), |t| t.to_string());
                        let status = format!(
                            "{} \u{b7} {} / {total}",
                            list_status_name(row.entry.status),
                            row.entry.progress
                        );
                        (Some(row.anime.clone()), status)
                    }
                    None => (state.anime(id).cloned(), "Not on your list".to_string()),
                }
            };
            let format = anime
                .as_ref()
                .map(|a| format_name(a.format))
                .filter(|f| !f.is_empty() && *f != "Unknown");
            let caption = match format {
                Some(f) => format!("{f} · {caption}"),
                None => caption,
            };
            let source = anime
                .as_ref()
                .and_then(|a| crate::posters::poster_for(&self.state, a, cx));
            // The best guess is the filled button.
            let pick = if i == 0 {
                btn_primary(theme, "This is it")
            } else {
                outline(theme, "This is it")
            };
            list = list.child(
                div()
                    .id(("np-page-cand-row", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(16.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .when(i > 0, |el| el.border_t_1().border_color(theme.border))
                    .hover(|s| s.bg(ink(0.04)))
                    .child(div().flex_none().child(poster(
                        theme,
                        ("np-page-cand-img", i),
                        source,
                        THUMB_W,
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(ui_size(layout::TEXT_BODY))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(cut_text(title)),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(ui_size(layout::TEXT_SMALL))
                                    .text_color(theme.text_faint)
                                    .child(cut_text(caption)),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(82.0))
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .child(Confidence::of(score).label()),
                    )
                    .child(
                        pick.py(px(4.0))
                            .id(("np-page-cand", i))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.emit(NowPlayingEvent::Picked);
                                this.state.update(cx, |s, cx| s.set_now_playing(id, cx));
                            })),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(section_title(theme, "Possible matches"))
            .child(list)
    }

    /// The cover, blurred, for the wash behind the hero; requested after this frame.
    fn np_cover_wash(&self, anime: &Anime, cx: &mut Context<Self>) -> Option<ImageSource> {
        let url = anime.cover_url.clone()?;
        if let Some(source) = self.state.read(cx).banner.get(&url, true) {
            return Some(source);
        }
        let state = self.state.clone();
        cx.defer(move |cx| state.update(cx, |s, cx| s.request_banner(&url, true, cx)));
        None
    }

    /// Title of episode `n`: AniZip's (cached mapping), else the one in the file name.
    fn np_episode_title(
        &mut self,
        id: AnimeId,
        n: u32,
        file: &str,
        cx: &mut Context<Self>,
    ) -> Option<SharedString> {
        if !matches!(self.mapping, Some((shown, _)) if shown == id) {
            self.mapping = Some((id, None));
            self.np_load_mapping(id, cx);
        }
        self.np_mapped_title(id, n)
            .or_else(|| {
                let parsed = seiton_matching::ParsedData::parse(file).episode_title;
                (!parsed.is_empty()).then_some(parsed)
            })
            .map(SharedString::from)
    }

    /// Episode `n`'s title from the loaded AniZip mapping of `id`.
    fn np_mapped_title(&self, id: AnimeId, n: u32) -> Option<String> {
        match &self.mapping {
            Some((shown, Some(m))) if *shown == id => m
                .episode(n)
                .and_then(|e| e.best_title())
                .map(str::to_string),
            _ => None,
        }
    }

    /// Episode titles (AniZip): from the cache, fetched when stale and online.
    fn np_load_mapping(&mut self, id: AnimeId, cx: &mut Context<Self>) {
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
}

/// The blurred cover at the top of the page, fading to transparent over a frosted page (#137)
/// or the glow (UI-27).
fn cover_wash(theme: &Theme, wash: Option<ImageSource>) -> impl gpui::IntoElement {
    // Opaque scrim for legibility; `faded_out` lets a translucent page or the glow show through.
    let bg = theme.bg;
    faded_out(
        div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(px(WASH_H))
            .overflow_hidden()
            .when_some(wash, |el, source| {
                el.child(
                    img(source)
                        .absolute()
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .opacity(0.6),
                )
            })
            .child(div().absolute().size_full().bg(linear_gradient(
                180.0,
                linear_color_stop(bg.opacity(0.2), 0.0),
                linear_color_stop(bg, 1.0),
            ))),
    )
}

/// Blurred cover fading into the page, with the poster, the identity column and the panel
/// on top. The panel wraps under the title in narrow windows.
fn hero_frame(
    theme: &Theme,
    wash: Option<ImageSource>,
    poster: AnyElement,
    ident: Div,
    panel: Option<Div>,
) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .child(cover_wash(theme, wash))
        .child(
            div()
                .relative()
                .px(px(PAGE_PAD))
                .pt(px(80.0))
                .flex()
                .flex_row()
                .flex_wrap()
                .items_end()
                .gap(px(36.0))
                .child(
                    div()
                        .flex_1()
                        // Poster, gap and the row of player controls with its close button.
                        .min_w(px(470.0))
                        .flex()
                        .flex_row()
                        .items_end()
                        .gap(px(36.0))
                        .child(poster)
                        .child(ident),
                )
                .children(panel),
        )
}

fn ident_column() -> Div {
    div()
        .flex_1()
        .min_w(px(220.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
}

/// "Playing in mpv" with a live dot; grey while a countdown is paused (the only time the
/// session knows mpv is paused) and once mpv closed the file.
fn live_line(theme: &Theme, open: bool, paused: bool) -> Div {
    let (dot, label) = if !open {
        (theme.text_faint, "Closed in mpv")
    } else if paused {
        (theme.text_faint, "Paused in mpv")
    } else {
        (theme.accent, "Playing in mpv")
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .text_size(ui_size(layout::TEXT_SMALL))
        .font_weight(gpui::FontWeight::MEDIUM)
        .child(div().size(px(7.0)).rounded_full().bg(dot))
        .child(label)
}

/// "Episode 12 / 28" and the episode title when known.
fn episode_line(theme: &Theme, n: u32, total: &str, title: Option<SharedString>) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_baseline()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_baseline()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_TITLE + 2.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(format!("Episode {n}")),
                )
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_BODY))
                        .text_color(theme.text_faint)
                        .child(format!("/ {total}")),
                ),
        )
        .when_some(title, |el, t| {
            el.child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child(t),
            )
        })
}

/// The card on the right of the hero.
fn panel_frame(theme: &Theme) -> Div {
    div()
        .flex_none()
        .w(px(PANEL_W))
        .flex()
        .flex_col()
        .gap(px(16.0))
        .p(px(20.0))
        .rounded(px(layout::CARD_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_card)
        .shadow_lg()
}

fn panel_head(theme: &Theme, title: &str, right: Option<Div>) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(section_title(theme, title))
        .children(right)
}

/// "11 → 12 of 28", plus the new status when the episode changes it.
fn change_line(
    theme: &Theme,
    from: Option<u32>,
    to: u32,
    total: &str,
    new_status: Option<&str>,
) -> Div {
    let from = from.map_or("-".to_string(), |f| f.to_string());
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_baseline()
        .gap(px(8.0))
        .child(
            div()
                .text_size(ui_size(layout::TEXT_TITLE))
                .text_color(theme.text_faint)
                .child(format!("{from} →")),
        )
        .child(
            div()
                .text_size(ui_size(layout::TEXT_PAGE_TITLE + 2.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(to.to_string()),
        )
        .child(
            div()
                .text_size(ui_size(layout::TEXT_BODY))
                .text_color(theme.text_faint)
                .child(format!("of {total}")),
        )
        .when_some(new_status, |el, status| {
            el.child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.accent)
                    .child(status.to_string()),
            )
        })
}

/// An icon and a short line: when the update happens, or what happened.
fn when_line(theme: &Theme, glyph: Icon, text: String) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .text_size(ui_size(layout::TEXT_BODY))
        .font_weight(gpui::FontWeight::MEDIUM)
        .child(icon(glyph).size(px(14.0)).text_color(theme.text_faint))
        .child(text)
}

/// A question the user answers with the buttons below it (accent, not warning).
fn ask_box(theme: &Theme, title: String, detail: Option<String>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .p(px(12.0))
        .rounded(px(layout::PANEL_RADIUS))
        .bg(theme.accent_wash)
        .border_1()
        .border_color(theme.accent.opacity(0.4))
        .child(
            div()
                .text_size(ui_size(layout::TEXT_BODY))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(title),
        )
        .children(detail.map(|d| {
            div()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .child(d)
        }))
}

fn quiet(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.text_muted)
        .child(text.into())
}

fn button_row() -> Div {
    div().flex().flex_row().items_center().gap(px(6.0))
}

/// Ghost button with bright text, for secondary actions.
fn outline(theme: &Theme, label: impl Into<SharedString>) -> Div {
    btn_ghost(theme, label).text_color(theme.text)
}

/// Whether the update reached AniList. Pending is a quiet grey "waiting": offline is normal.
fn sync_chip(theme: &Theme, queued: Option<&QueueItem>) -> Div {
    let (glyph, text, color) = match queued {
        None => (Icon::Check, "Synced", theme.text_faint),
        Some(q) if q.in_flight => (Icon::Sync, "Sending\u{2026}", theme.text_muted),
        Some(_) => (Icon::Cloud, "Waiting to sync", theme.text_muted),
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(color)
        .child(icon(glyph).size(px(12.0)).text_color(color))
        .child(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_read_plainly() {
        assert_eq!(
            phase_text(Phase::Watching { percent: 85 }),
            "Updates at 85% watched"
        );
        assert!(phase_text(Phase::Confirming { due: true }).contains("Skips ahead"));
        assert!(phase_text(Phase::Denied(DenyReason::OutsideLibrary)).contains("library"));
    }

    #[test]
    fn clocks() {
        assert_eq!(clock(754.9), "12:34");
        assert_eq!(clock(5.0), "0:05");
        assert_eq!(clock(3725.0), "1:02:05");
        assert_eq!(clock(-3.0), "0:00");
    }

    #[test]
    fn skipped_episodes() {
        assert_eq!(skipped_text(11, 12), None);
        assert_eq!(skipped_text(11, 11), None);
        assert_eq!(skipped_text(0, 0), None);
        assert_eq!(
            skipped_text(11, 13).as_deref(),
            Some("Also marks episode 12 watched.")
        );
        assert_eq!(
            skipped_text(11, 14).as_deref(),
            Some("Also marks episodes 12 and 13 watched.")
        );
        assert_eq!(
            skipped_text(11, 17).as_deref(),
            Some("Also marks episodes 12\u{2013}16 watched.")
        );
    }

    #[test]
    fn neighbors_handle_single_and_double_episodes() {
        assert_eq!(neighbor_episodes(&[1], 1, Some(12)), (None, Some(2)));
        assert_eq!(neighbor_episodes(&[5], 5, Some(12)), (Some(4), Some(6)));
        assert_eq!(neighbor_episodes(&[12], 12, Some(12)), (Some(11), None));
        assert_eq!(neighbor_episodes(&[12], 12, None), (Some(11), Some(13)));
        // Double episode: previous is before the first, next is after the last.
        assert_eq!(neighbor_episodes(&[1, 2], 2, Some(12)), (None, Some(3)));
        assert_eq!(neighbor_episodes(&[5, 6], 6, Some(12)), (Some(4), Some(7)));
        assert_eq!(neighbor_episodes(&[11, 12], 12, Some(12)), (Some(10), None));
        // Unnumbered / special has no neighbors.
        assert_eq!(neighbor_episodes(&[], 0, Some(12)), (None, None));
        // Single-episode movie falls back to 1 and has neither prev nor next.
        assert_eq!(neighbor_episodes(&[], 1, Some(1)), (None, None));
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
