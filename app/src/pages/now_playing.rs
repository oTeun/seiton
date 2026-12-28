//! Now Playing page (NAV-12, NP-01): the episodes of the anime mpv has open as a carousel, the
//! one that plays in the middle. Above it the anime and the list update it causes, under it the
//! title and the player controls. When the episode is over it glides on to the next one, which
//! starts by itself. Media that was not recognized shows candidates instead (NP-12).
//!
//! The page is its own view (#299): it asks the [`Shell`] for app-wide things (the anime page,
//! the search, off-list anime) through [`NowPlayingEvent`]s.

mod carousel;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, DispatchPhase, Div, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement as _, Pixels, Point, Render, ScrollDelta, ScrollHandle,
    ScrollWheelEvent, SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas,
    div, prelude::FluentBuilder as _, px,
};
use seiton_core::episodes::{Airing, airing, episode_count};
use seiton_core::format::{format_name, list_status_name};
use seiton_core::{Anime, AnimeId, FuzzyDate};
use seiton_mapping::AnimeMapping;
use seiton_player::{DenyReason, Phase};
use seiton_ui::button::{btn_ghost, btn_primary, icon_button_sized};
use seiton_ui::cut_text::cut_text;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::episode::{
    ART_ASPECT, CAROUSEL_RING, CarouselCardModel, EpisodeAction, EpisodeArt, action_ring,
    carousel_card,
};
use seiton_ui::focus;
use seiton_ui::frost::sides_faded;
use seiton_ui::hover::{HoverFades, hover_amount, hover_listener, wash_layer};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::motion::{fade_quick, lerp};
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, grey, ink, layout};
use seiton_ui::typography::{MONO_FONT, tabular, ui_size};

use self::carousel::{About, Centre, Go, Place, Stage};
use super::anime_episodes::{episode_caption, episode_ref};
use super::anime_item::{Collections, ItemHost, Step};
use super::cards::CardHost as _;
use super::play_menu::Confidence;
use super::releases::EpisodeRef;
use super::schedule::card::format_retry_in;
use super::schedule::strip::Strip;
use super::section_title;
use super::slider::{Slot, drag_tracker, fraction};
use crate::episode_downloads::{EpisodeClick, EpisodeDownload, EpisodeOffer, WaitReason};
use crate::playing::{Recognized, neighbor_episodes};
use crate::shell::{ContextMenu, Shell};
use crate::state::AppState;
use crate::stills::{EpisodeImage, episode_image, large_backdrop};

/// How many matcher candidates the page lists (NP-12).
const CANDIDATES: usize = 10;
/// Width of the page when the media was not recognized.
const COLUMN_W: f32 = 640.0;
/// The cards fade out over this much at both sides of the page.
const SIDE_FADE: f32 = 110.0;
/// Black over a card that is not in the library, and what a card beside the middle has left of
/// its own.
const MISSING_DIM: f32 = 0.5;
/// Black over a neighbour under the pointer.
const HOVER_DIM: f32 = 0.2;
/// A sideways scroll of this much at once is a notch of a wheel: one episode.
const NOTCH: f32 = 60.0;
/// Between two notches, so one turn of the wheel is not five episodes.
const NOTCH_PAUSE: Duration = Duration::from_millis(70);
/// The fingers have left the touchpad: the carousel comes to rest on an episode.
const PAN_IDLE: Duration = Duration::from_millis(130);
/// Cover width in the candidate rows.
const THUMB_W: f32 = 30.0;
/// Diameter of the playback bar's seek knob.
const SEEK_KNOB: f32 = 16.0;
/// Thickness of the playback bar.
const SEEK_TRACK: f32 = 8.0;
/// Step for the back/forward skip buttons, in seconds.
const SEEK_STEP_SECS: f64 = 10.0;
/// Maximum time to hold an optimistic seek target if mpv does not answer.
const PENDING_SEEK_TIMEOUT: Duration = Duration::from_secs(2);
/// Side transport buttons (prev/next episode, back/forward 10 s).
const CTRL_SIDE: f32 = 40.0;
/// Central play/pause button (largest in the row).
const CTRL_PLAY: f32 = 48.0;
/// The icons in them.
const CTRL_ICON: f32 = 20.0;
/// Line height of the anime's name and of the row it stands in.
const NAME_LINE: f32 = 34.0;
/// Names longer than this are set smaller: the list update stands beside them.
const LONG_NAME: usize = 22;
/// Line height of the episode's title and of a long name.
const TITLE_LINE: f32 = 30.0;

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

/// An episode, and where its releases open.
type ReleaseAnchor = (EpisodeRef, Bounds<Pixels>);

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

/// The update at the right above the card, in a few words. Later and done need more than words.
fn update_text(phase: Phase, n: u32) -> Option<(Icon, String)> {
    Some(match phase {
        Phase::Idle => return None,
        Phase::Watching { percent } => (Icon::History, format!("Updates at {percent}%")),
        Phase::Confirming { .. } => (Icon::Info, "Skips ahead".into()),
        Phase::Committed => (Icon::Check, format!("Updated to episode {n}")),
        Phase::Cancelled => (Icon::Close, "Update cancelled".into()),
        Phase::Denied(DenyReason::AlreadyWatched) => (Icon::Check, "Already watched".into()),
        Phase::Denied(r) => (
            Icon::Info,
            match r {
                DenyReason::OutsideLibrary => "Outside library folders",
                DenyReason::SkipsAhead => "Skips ahead",
                _ => "Not a numbered episode",
            }
            .into(),
        ),
    })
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

/// The episodes an update to `to` marks watched on the way, from `progress`: "Skips 12",
/// "Skips 12-15". `None` when nothing is skipped.
fn skipped_text(progress: u32, to: u32) -> Option<String> {
    let (first, last) = (progress + 1, to.checked_sub(1)?);
    match last.checked_sub(first)? {
        0 => Some(format!("Skips {first}")),
        _ => Some(format!("Skips {first}\u{2013}{last}")),
    }
}

/// How the download of an episode is getting on, under its picture.
fn download_text(d: &EpisodeDownload) -> SharedString {
    match d {
        EpisodeDownload::Searching { .. } => "Searching".into(),
        EpisodeDownload::Waiting(WaitReason::Queued) => "Queued".into(),
        EpisodeDownload::Waiting(WaitReason::DriveOffline(_)) => "Drive offline".into(),
        EpisodeDownload::Waiting(WaitReason::Retry { next_at, .. }) => {
            format_retry_in(*next_at, AppState::now())
        }
        EpisodeDownload::Waiting(WaitReason::ClientOffline { .. })
        | EpisodeDownload::ClientOffline { .. } => d.hint().into(),
        EpisodeDownload::Held(_) => "On hold".into(),
        EpisodeDownload::Failed { .. } | EpisodeDownload::TransferFailed { .. } => "Failed".into(),
        EpisodeDownload::Running { paused: true, .. } => "Paused".into(),
        EpisodeDownload::Running { progress, .. } => {
            format!("{}%", (progress * 100.0).floor()).into()
        }
        EpisodeDownload::Downloaded | EpisodeDownload::Complete => "Downloaded".into(),
    }
}

/// What the page shows, read from the state once per frame.
struct Playing {
    /// mpv has the episode open and it is not over: the player controls are there.
    live: bool,
    /// mpv still has the file open, also at its end.
    open: bool,
    paused: bool,
    phase: Phase,
    recognized: Option<Recognized>,
    position: Option<(f64, f64)>,
    media: MediaKey,
    /// File name, else mpv's media title.
    name: String,
    /// The episodes in the file.
    numbers: Vec<u32>,
    about: About,
    /// Seconds left of the countdown, and how far it is.
    left: Option<u64>,
    countdown: Option<f32>,
}

impl Playing {
    /// Whether `n` is in the file that plays, or that is over.
    fn is_current(&self, n: u32) -> bool {
        n == self.about.n || self.numbers.contains(&n)
    }
}

/// What the carousel knows about the anime: read once per draw, from memory only (#125).
struct Show {
    id: AnimeId,
    anime: Option<Anime>,
    mapping: Option<Arc<AnimeMapping>>,
    /// The first and last episode; an opening or special stands alone as 0.
    episodes: (u32, u32),
    /// Watched up to here.
    progress: u32,
    available: Vec<u32>,
    away: Vec<u32>,
    today: FuzzyDate,
}

/// One episode of it.
struct Episode {
    n: u32,
    file: bool,
    away: bool,
    current: bool,
    aired: Airing,
    offer: EpisodeOffer,
}

impl Episode {
    /// There is no file, though it may be playing from somewhere else.
    fn missing(&self) -> bool {
        !self.file && !self.current
    }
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
    /// Show the releases of an episode below these bounds.
    Releases(EpisodeRef, Bounds<Pixels>),
}

/// The Now Playing page as its own view (#299, like Torrents in #126).
pub struct NowPlayingPage {
    state: Entity<AppState>,
    /// The Shell's page scroll, shared so its Back/Forward scroll restore (UX.md N3) covers
    /// this page.
    scroll: ScrollHandle,
    /// AniZip episodes of the anime playing (`None` while loading or when there is no mapping).
    mapping: Option<(AnimeId, Option<Arc<AnimeMapping>>)>,
    /// For the shared item helpers; a plain page never has a selection.
    items: Collections,
    /// The anime whose context menu the Shell shows, as it last handed it over.
    menu_anime: Option<AnimeId>,
    /// The carousel, with episode numbers for days.
    strip: Strip,
    centre: Centre,
    /// The last notch of the wheel.
    notch: Option<Instant>,
    /// When a pan on the touchpad counts as over.
    settle_at: Option<Instant>,
    /// The page in the window, measured while painting.
    page: Rc<Cell<Bounds<Pixels>>>,
    /// The line under the picture of an episode without a file: its releases open below it.
    anchor: Rc<RefCell<Option<ReleaseAnchor>>>,
    /// Bounds of the playback seek bar, recorded on paint.
    seek_slot: Slot,
    /// Active drag on the playback seek bar.
    seek_drag: Option<SeekDrag>,
    /// Last seek sent to mpv, held until mpv reports the new position.
    pending_seek: Option<PendingSeek>,
}

impl Show {
    fn meta(&self, n: u32) -> Option<&seiton_mapping::EpisodeMeta> {
        self.mapping.as_deref()?.episode(n)
    }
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.page(window, cx)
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
            NowPlayingEvent::Releases(of, at) => self.open_releases(of.clone(), *at, window, cx),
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
        cx.subscribe(
            &state,
            |_, _, _: &crate::stills::EpisodeImagesChanged, cx| cx.notify(),
        )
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
            strip: Strip::new(),
            centre: Centre::default(),
            notch: None,
            settle_at: None,
            page: Rc::default(),
            anchor: Rc::default(),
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

    /// The page is shown anew: it starts at the episode it is about.
    pub(crate) fn opened(&mut self, cx: &mut Context<Self>) {
        self.centre.forget();
        self.settle_at = None;
        cx.notify();
    }

    /// Where the releases of episode `n` can open, while its card is in the middle.
    pub(crate) fn visible_episode_anchor(&self, id: AnimeId, n: u32) -> Option<ReleaseAnchor> {
        let anchor = self.anchor.borrow();
        anchor.clone().filter(|(of, _)| of.id == id && of.n == n)
    }

    fn playing(&self, cx: &App) -> Playing {
        let state = self.state.read(cx);
        let now = &state.now;
        let (path, media_title) = now.media.clone().unwrap_or((None, None));
        let name = path
            .as_deref()
            .and_then(|p| std::path::Path::new(p).file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .or(media_title)
            .unwrap_or_default();
        let done = now.finished();
        let next = done.as_ref().and(state.up_next()).map(|(_, n)| n);
        // The update is gone 30 seconds after mpv closed; the episode stays.
        let recognized = now
            .recognized
            .clone()
            .or_else(|| Some(done.as_ref()?.recognized.clone()));
        let (at, open) = (Instant::now(), now.media.is_some());
        let left = now.countdown.seconds_left(at);
        Playing {
            // Seeking back from the end in mpv brings the controls back.
            live: open && next.is_none(),
            open,
            paused: now.paused,
            phase: now.phase(),
            about: About {
                n: recognized.as_ref().map_or(0, |r| r.number),
                next,
                waits: now.countdown.is_on() && left.is_none(),
            },
            recognized,
            position: now.position,
            media: now.media.clone(),
            name,
            numbers: match (&done, now.session.episode()) {
                (Some(done), _) => done.numbers.clone(),
                (None, Some(e)) => e.numbers.clone(),
                (None, None) => Vec::new(),
            },
            left,
            countdown: now.countdown.progress(at),
        }
    }

    /// The whole page; drawn without the usual title header, like the anime page.
    fn page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        self.state.update(cx, |s, cx| s.poll_transfers(cx));
        self.anchor.take();
        let p = self.playing(cx);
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
        match p.recognized.clone() {
            Some(r) => self.np_page(&theme, &p, &r, window, cx),
            None if p.open => self.np_unrecognized(&theme, &p, cx),
            None => div().into_any_element(),
        }
    }

    // ---- the carousel (NP-01) --------------------------------------------------------------

    fn np_page(
        &mut self,
        theme: &Theme,
        p: &Playing,
        r: &Recognized,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.want_anime([r.anime_id], cx);
        let page = div()
            .id("np-page")
            .relative()
            .size_full()
            .overflow_hidden()
            .child(self.measured(cx));
        let page_at = self.page.get();
        let (w, h) = (
            f32::from(page_at.size.width),
            f32::from(page_at.size.height),
        );
        if w <= 0.0 {
            return page.into_any_element();
        }
        let text = f32::from(window.rem_size()) / 16.0;
        let stage = Stage::new(w, h, text);
        let show = self.show(p, r, cx);
        let slides = self.strip.is_moving();
        self.move_strip(p, &show, &stage, window, cx);

        let mid = self.episode(&show, p, self.strip.day().max(0) as u32, cx);

        let gap = layout::SPACE_LG * text;
        let foot = stage.top + stage.card_h + gap;
        let beside = || {
            div()
                .absolute()
                .left(px(stage.text_left()))
                .w(px(stage.text_w))
        };
        // A long name grows upward, where there is room.
        let lines = if stage.top > 2.0 * NAME_LINE * text + gap {
            2
        } else {
            1
        };
        page.child(self.np_cards(theme, p, &show, &stage, slides, window, cx))
            .child(
                beside()
                    .bottom(px(h - stage.top + gap))
                    .flex()
                    .flex_row()
                    .items_end()
                    .justify_between()
                    .gap(px(layout::SPACE_XL))
                    .child(self.np_name(r, lines, cx))
                    .children(self.np_update(theme, p, r, cx)),
            )
            .child(
                beside()
                    .top(px(foot))
                    .child(self.np_caption(theme, p, &show, &mid, cx)),
            )
            .children(p.live.then(|| {
                beside()
                    .top(px(foot + (TITLE_LINE + layout::SPACE_SM) * text))
                    .child(self.np_controls_of(theme, p, r, cx))
            }))
            .into_any_element()
    }

    /// The carousel itself: the cards, and what moves them. `slides`: it moved in this frame.
    #[allow(clippy::too_many_arguments)]
    fn np_cards(
        &self,
        theme: &Theme,
        p: &Playing,
        show: &Show,
        stage: &Stage,
        slides: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (at, reach) = (self.strip.at(), stage.reach());
        let mut near: Vec<(u32, f32)> = (show.episodes.0..=show.episodes.1)
            .map(|n| (n, n as f32 - at))
            .filter(|(_, d)| d.abs() < reach)
            .collect();
        // The one in the middle is drawn last, over the others' edges.
        near.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()));
        let mid = self.strip.day().max(0) as u32;
        let mut cards = Vec::with_capacity(near.len());
        for (n, d) in near {
            let e = self.episode(show, p, n, cx);
            let place = stage.place(d);
            if slides {
                hover_ends(n, place, self.page.get().origin, window, cx);
            }
            cards.push(self.np_card(theme, p, show, &e, place, n == mid, window, cx));
        }
        let cards = div()
            .id("np-cards")
            .absolute()
            .inset_0()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_press))
            .on_scroll_wheel(cx.listener(Self::on_wheel))
            .children(cards)
            .child(self.strip_pointer(cx))
            // Over the cards while dragging: they neither light up nor take the click.
            .when(self.strip.is_dragging(), |el| {
                el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .cursor(CursorStyle::ClosedHand),
                )
            });
        sides_faded(SIDE_FADE, cards)
    }

    /// Stores where its parent is and draws the page again when it changed.
    fn measured(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (page_at, page) = (self.page.clone(), cx.entity().entity_id());
        canvas(
            move |at, _, cx| {
                if page_at.replace(at) != at {
                    cx.defer(move |cx| cx.notify(page));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    fn show(&mut self, p: &Playing, r: &Recognized, cx: &mut Context<Self>) -> Show {
        let id = r.anime_id;
        if !matches!(self.mapping, Some((shown, _)) if shown == id) {
            self.mapping = Some((id, None));
            self.np_load_mapping(id, cx);
        }
        let mapping = self.mapping.as_ref().and_then(|(_, m)| m.clone());
        let state = self.state.read(cx);
        let anime = state.anime(id).cloned();
        let progress = state.row(id).map_or(0, |r| r.entry.progress);
        let (available, away) = state
            .library()
            .map_or_else(Default::default, |l| (l.episodes(id).to_vec(), l.away(id)));
        let known = mapping.as_ref().map_or(0, |m| m.main_episode_count());
        let known = known.max(available.iter().copied().max().unwrap_or(0));
        let count = anime
            .as_ref()
            .map_or(known, |a| episode_count(a, progress, known));
        let last = p.numbers.iter().copied().fold(r.number, u32::max);
        Show {
            id,
            anime,
            mapping,
            episodes: match r.number {
                0 => (0, 0),
                _ => (1, count.max(last)),
            },
            progress,
            available,
            away,
            today: AppState::today(),
        }
    }

    fn episode(&self, show: &Show, p: &Playing, n: u32, cx: &App) -> Episode {
        let current = p.is_current(n);
        let file = show.available.contains(&n);
        let away = show.away.contains(&n);
        let date = show.meta(n).and_then(|m| m.air_date.as_deref());
        let aired = match &show.anime {
            Some(a) if !current => airing(a, n, date.map(FuzzyDate::parse), show.today),
            _ => Airing::Unknown,
        };
        let upcoming = matches!(aired, Airing::Upcoming { .. });
        let state = self.state.read(cx);
        Episode {
            n,
            file,
            away,
            current,
            aired,
            offer: state.episode_offer(show.id, n, file, away, upcoming),
        }
    }

    /// Bring the carousel to the episode it belongs on when that changed, and move it on.
    fn move_strip(
        &mut self,
        p: &Playing,
        show: &Show,
        stage: &Stage,
        window: &mut Window,
        cx: &App,
    ) {
        let now = Instant::now();
        let (first, last) = show.episodes;
        self.strip
            .set_range(stage.step(), first as i32, last as i32);
        let to = p.about.centre();
        match self.centre.follow(show.id, to) {
            Go::Stay => {}
            Go::Jump => self.strip.jump(to as i32),
            Go::Glide => {
                self.settle_at = None;
                self.strip.glide(to as i32, now);
            }
        }
        if self.settle_at.is_some_and(|t| now >= t) {
            self.settle_at = None;
            self.strip.settle(now);
        }
        let reduced = cx.reduce_motion();
        let moves = self.strip.tick(now, reduced);
        // With reduced motion only the seconds of the countdown change.
        if moves || self.settle_at.is_some() || (p.countdown.is_some() && !reduced) {
            window.request_animation_frame();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn np_card(
        &self,
        theme: &Theme,
        p: &Playing,
        show: &Show,
        e: &Episode,
        at: Place,
        mid: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let n = e.n;
        let key = card_key(n);
        let hover = hover_amount(&key, window, cx);
        let missing = e.missing();
        let dim = match (missing, mid) {
            (true, _) => MISSING_DIM + at.dim / 3.0,
            (false, true) => at.dim,
            (false, false) => lerp(at.dim, HOVER_DIM.min(at.dim), hover),
        };
        let counts = p.about.next == Some(n) && p.countdown.is_some();
        let bar = match &e.offer.download {
            _ if counts => p.countdown.filter(|_| !cx.reduce_motion()),
            Some(d) => d.progress(),
            None => None,
        };
        let model = CarouselCardModel {
            number: (n > 0).then_some(n),
            watched: n > 0 && n <= show.progress,
            art: self.np_art(show, e, cx),
            width: at.w,
            near: at.near,
            dim,
            missing,
            number_right: at.number_right,
            number_opacity: at.number_opacity,
            bar,
        };
        let ring = self.np_ring(theme, p, e, at, mid, hover, window, cx);
        let stop = (n == p.about.centre() && !p.live && (counts || p.open) && at.near > 0.0)
            .then(|| self.np_stop(theme, p.open, at.near, cx));
        let card = carousel_card(theme, &model, ring, stop);
        let card = if mid {
            focus::control(card, theme)
        } else {
            card
        };
        // On whole device pixels, so the lines and the text of a card move as one.
        let scale = window.scale_factor();
        let snap = |v: f32| px((v * scale).round() / scale);
        card.id(("np-ep", n as usize))
            .absolute()
            .left(snap(at.x))
            .top(snap(at.y))
            .cursor_pointer()
            .on_hover(hover_listener(key, window))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.strip.day() == n as i32 {
                    this.act(n, cx);
                } else {
                    this.browse(cx);
                    this.strip.glide(n as i32, Instant::now());
                }
            }))
            .into_any_element()
    }

    /// The ring of a card: what a click on the card in the middle does. Beside it, while an
    /// episode plays, it shows under the pointer and plays that one.
    #[allow(clippy::too_many_arguments)]
    fn np_ring(
        &self,
        theme: &Theme,
        p: &Playing,
        e: &Episode,
        at: Place,
        mid: bool,
        hover: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let n = e.n;
        let plays = p.live && e.current;
        let action = match (plays, p.paused) {
            (true, true) => EpisodeAction::Play,
            (true, false) => EpisodeAction::Pause,
            _ if e.away && !e.file => return None,
            _ => e.offer.action,
        };
        let beside = !mid && p.live && !e.missing();
        let opacity = if beside {
            hover
        } else if plays && !p.paused {
            at.near * hover
        } else {
            at.near
        };
        if opacity <= 0.0 {
            return None;
        }
        let key = ring_key(n);
        let fill = if beside {
            hover_amount(&key, window, cx)
        } else {
            hover
        };
        let ring = action_ring(
            theme,
            ("np-ring-spin", n as usize),
            action,
            CAROUSEL_RING,
            fill,
        )?;
        Some(
            ring.absolute()
                .left(px(at.ring_x - CAROUSEL_RING / 2.0))
                .top(px((at.w * ART_ASPECT - CAROUSEL_RING) / 2.0))
                .opacity(opacity)
                .id(("np-ring", n as usize))
                .when(beside, |el| {
                    el.on_hover(hover_listener(key, window))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            // The card under it only moves the carousel.
                            cx.stop_propagation();
                            this.act(n, cx);
                        }))
                })
                .into_any_element(),
        )
    }

    /// The X on the picture: no next episode now, and mpv closes when it still stands at the end.
    fn np_stop(&self, theme: &Theme, open: bool, near: f32, cx: &mut Context<Self>) -> AnyElement {
        focus::control(div(), theme)
            .id("np-page-stop")
            .size(px(CTRL_SIDE))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(grey(0).opacity(0.5))
            .text_color(grey(255))
            .opacity(near)
            .cursor_pointer()
            .occlude()
            .hover(|s| s.bg(grey(0).opacity(0.8)))
            .child(icon(Icon::Close).size(px(CTRL_ICON)))
            .tooltip(text_tooltip(if open { "Close player" } else { "Stop" }))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.state.update(cx, |s, cx| s.stop_watching(cx));
            }))
            .into_any_element()
    }

    /// The picture of an episode: a frame of its file, the still, or the banner.
    fn np_art(&self, show: &Show, e: &Episode, cx: &mut Context<Self>) -> EpisodeArt {
        let state = self.state.read(cx);
        let unseen = !e.current && e.n > show.progress;
        let look = &state.settings.appearance;
        let still = episode_image(
            &self.state,
            EpisodeImage {
                id: show.id,
                n: e.n,
                still_url: show
                    .meta(e.n)
                    .and_then(|m| m.image.as_deref())
                    .filter(|u| !u.is_empty()),
                has_file: e.file,
                blur: look.blur_unwatched_stills && unseen,
                large: true,
            },
            cx,
        );
        match (still, &show.anime) {
            (Some(image), _) => EpisodeArt::Still(image),
            (None, Some(anime)) => large_backdrop(&self.state, anime, cx),
            (None, None) => EpisodeArt::Empty,
        }
    }

    /// The user looks around: nothing starts by itself any more.
    fn browse(&mut self, cx: &mut Context<Self>) {
        self.settle_at = None;
        self.state.update(cx, |s, cx| s.stop_countdown(cx));
        cx.notify();
    }

    /// Do what the ring on episode `n` shows.
    fn act(&mut self, n: u32, cx: &mut Context<Self>) {
        let p = self.playing(cx);
        let Some(r) = p.recognized.clone() else {
            return;
        };
        if p.live && p.is_current(n) {
            self.state.read(cx).set_paused(!p.paused);
            return;
        }
        let show = self.show(&p, &r, cx);
        let (id, e) = (show.id, self.episode(&show, &p, n, cx));
        match e.offer.click {
            EpisodeClick::Play => {
                self.strip.glide(n as i32, Instant::now());
                self.state.update(cx, |s, cx| s.play_episode(id, n, cx));
            }
            EpisodeClick::Pick => {
                if let Some((of, at)) = self.visible_episode_anchor(id, n) {
                    cx.emit(NowPlayingEvent::Releases(of, at));
                }
            }
            EpisodeClick::Download => self
                .state
                .update(cx, |s, cx| s.click_download(id, n, None, cx)),
            EpisodeClick::Nothing => {}
        }
        cx.notify();
    }

    /// Left and Right move the carousel by an episode.
    pub(crate) fn key(&mut self, step: Step, cx: &mut Context<Self>) {
        let by = match step {
            Step::Left => -1,
            Step::Right => 1,
            Step::Up | Step::Down => return,
        };
        self.browse(cx);
        self.strip.key(by, Instant::now());
    }

    fn on_press(&mut self, ev: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.settle_at = None;
        self.strip.press(at(ev.position), 0.0, Instant::now());
        cx.notify();
    }

    fn on_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.strip.is_held() {
            return;
        }
        if ev.pressed_button != Some(MouseButton::Left) {
            // The button came up where the window did not see it.
            self.on_release(cx);
        } else if self.strip.drag(at(ev.position), Instant::now()) {
            self.browse(cx);
        }
    }

    /// True when the click must not reach a card.
    fn on_release(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.strip.is_held() {
            return false;
        }
        cx.notify();
        self.strip
            .release_to_day(Instant::now(), cx.reduce_motion())
    }

    /// A wheel goes one episode per notch, a touchpad moves the carousel with the fingers.
    fn on_wheel(&mut self, ev: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let longest = |x: f32, y: f32| if x.abs() > y.abs() { -x } else { -y };
        let now = Instant::now();
        let (by, notch) = match ev.delta {
            ScrollDelta::Lines(l) => (longest(l.x, l.y), true),
            ScrollDelta::Pixels(d) => {
                let by = longest(f32::from(d.x), f32::from(d.y));
                (by, by.abs() >= NOTCH)
            }
        };
        if by == 0.0 {
            return;
        }
        if !notch {
            self.browse(cx);
            self.strip.wheel(by, false, now);
            self.settle_at = Some(now + PAN_IDLE);
        } else if self
            .notch
            .is_none_or(|t| now.duration_since(t) >= NOTCH_PAUSE)
        {
            self.notch = Some(now);
            self.browse(cx);
            self.strip.step_days(by.signum() as i32, now);
        }
    }

    /// Follows the pointer anywhere in the window while the button is down.
    fn strip_pointer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let page = cx.weak_entity();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let moved = page.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = moved.update(cx, |this, cx| this.on_move(ev, cx));
                    }
                });
                // Bubbling reaches this before the cards, which were drawn earlier.
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble
                        && ev.button == MouseButton::Left
                        && page
                            .update(cx, |this, cx| this.on_release(cx))
                            .unwrap_or(false)
                    {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    /// The anime's name, in at most `lines` lines. It opens the anime page.
    fn np_name(
        &self,
        r: &Recognized,
        lines: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = r.anime_id;
        let (size, line) = if r.title.chars().count() > LONG_NAME {
            (layout::TEXT_PAGE_TITLE, TITLE_LINE)
        } else {
            (layout::TEXT_DISPLAY, NAME_LINE)
        };
        let name = div()
            .id("np-page-title")
            .min_w_0()
            .block_mouse_except_scroll()
            .text_size(ui_size(size))
            .line_height(ui_size(line))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .map(|el| at_most(el, lines))
            .child(cut_text(r.title.clone()));
        // #109: the shared click rules (open, right-click menu, drag) and hover preview.
        Self::item_events(
            seiton_ui::anime::with_preview(name, Some(self.preview_fn(id, cx))),
            id,
            super::anime_item::ItemScope::Plain,
            cx,
        )
    }

    /// The list update (NP-02/05): when it happens or that it did, and what can be done about it.
    fn np_update(
        &self,
        theme: &Theme,
        p: &Playing,
        r: &Recognized,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let n = r.number;
        let state = self.state.read(cx);
        let (glyph, mut text) = update_text(p.phase, n)?;
        let mut actions = Vec::new();
        let action = |button: Div| button.text_size(ui_size(layout::TEXT_FIELD));
        let accept = |label: String| {
            action(outline(theme, label))
                .id("np-page-update")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, cx| s.accept_update(cx));
                }))
        };
        let cancel = || {
            action(btn_ghost(theme, "Cancel"))
                .id("np-page-cancel")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, cx| s.cancel_update(cx));
                }))
        };
        match p.phase {
            Phase::Watching { .. } => {
                actions.extend([accept("Update now".into()), cancel()]);
            }
            // A question for the user, not a warning (NP-03).
            Phase::Confirming { .. } => {
                let progress = state.row(r.anime_id).map(|row| row.entry.progress);
                if let Some(skipped) = progress.and_then(|at| skipped_text(at, n)) {
                    text = skipped;
                }
                actions.extend([accept(format!("Update to {n}")), cancel()]);
            }
            // Cancelled from here or the now bar: still possible to update.
            Phase::Cancelled => actions.push(accept(format!("Update to {n}"))),
            Phase::Committed if state.now.commit_undo.is_some() => {
                actions.push(action(outline(theme, "Undo")).id("np-page-undo").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |s, cx| s.undo_commit(cx));
                    }),
                ));
            }
            _ => {}
        }
        let color = if p.phase == Phase::Committed {
            theme.success
        } else {
            theme.text_faint
        };
        Some(
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout::SPACE_SM))
                .min_h(ui_size(NAME_LINE))
                .block_mouse_except_scroll()
                .whitespace_nowrap()
                .text_size(ui_size(layout::TEXT_TITLE))
                .text_color(theme.text_muted)
                .font_features(tabular())
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(layout::SPACE_XS_SM))
                        .child(icon(glyph).size(px(18.0)).text_color(color))
                        .child(text),
                )
                .children(actions),
        )
    }

    /// The line under the picture: the episode's title, and where it stands.
    fn np_caption(
        &self,
        theme: &Theme,
        p: &Playing,
        show: &Show,
        e: &Episode,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = self.np_title(p, show, e.n);
        let number = theme.text;
        let state: Option<Div> = match (&e.offer.download, p.left) {
            (_, Some(left)) if p.about.next == Some(e.n) => Some(
                div()
                    .flex()
                    .flex_row()
                    .child("Next episode in\u{a0}")
                    .child(div().text_color(number).child(left.to_string())),
            ),
            _ if e.current => None,
            (Some(d), _) => Some(div().child(download_text(d))),
            _ if e.away && !e.file => Some(div().child("Drive offline")),
            _ if matches!(e.aired, Airing::Upcoming { .. }) => {
                Some(div().child(episode_caption(e.aired, None)))
            }
            _ if !e.file => Some(div().child("Not in library")),
            // Looking around: the player under this line is another episode's.
            _ if p.live && p.about.n > 0 => Some(div().child(format!("Playing {}", p.about.n))),
            _ => (p.about.next == Some(e.n)).then(|| div().child("Next episode")),
        };
        // The releases of an episode without a file open under this line.
        let anchor = e.missing().then_some(()).and(show.anime.as_ref()).map(|a| {
            let (of, slot) = (episode_ref(a, e.n), self.anchor.clone());
            canvas(
                move |at, _, _| {
                    slot.replace(Some((of, at)));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
        });
        let line = div()
            .relative()
            .flex()
            .flex_row()
            .items_start()
            .justify_between()
            .gap(px(layout::SPACE_LG))
            .line_height(ui_size(TITLE_LINE))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    // The player controls are right under it.
                    .map(|el| at_most(el, if p.live { 1 } else { 2 }))
                    .child(cut_text(title)),
            )
            .children(state.map(|s| {
                s.flex_none()
                    .whitespace_nowrap()
                    .text_size(ui_size(layout::TEXT_SECTION))
                    .text_color(theme.text_muted)
                    .font_features(tabular())
            }))
            .children(anchor);
        if cx.reduce_motion() {
            line.into_any_element()
        } else {
            fade_quick(("np-caption", e.n as usize), line).into_any_element()
        }
    }

    /// Title of episode `n`: AniZip's, else the one in the name of the file that plays.
    fn np_title(&self, p: &Playing, show: &Show, n: u32) -> SharedString {
        if let Some(title) = show.meta(n).and_then(|m| m.best_title()) {
            return title.to_owned().into();
        }
        let named = || seiton_matching::ParsedData::parse(&p.name).episode_title;
        let named = p.is_current(n).then(named).filter(|t| !t.is_empty());
        match (named, n) {
            (Some(title), _) => title.into(),
            (None, 0) => p.name.clone().into(),
            (None, n) => format!("Episode {n}").into(),
        }
    }

    // ---- the player ------------------------------------------------------------------------

    /// The player controls of a recognized episode: the update point on the bar, and the episodes
    /// before and after it that the library has.
    fn np_controls_of(
        &self,
        theme: &Theme,
        p: &Playing,
        r: &Recognized,
        cx: &mut Context<Self>,
    ) -> Div {
        // The update point is only a place on the bar in percent mode (NP-09).
        let marker = match p.phase {
            Phase::Watching { percent } => Some(percent),
            _ => None,
        };
        let (prev, next) = neighbor_episodes(&p.numbers, r.number, r.total);
        let library = self.state.read(cx).library();
        let in_library = |n: Option<u32>| {
            let n = n?;
            library?.find_episode(r.anime_id, n)?;
            Some((r.anime_id, n))
        };
        let (prev, next) = (in_library(prev), in_library(next));
        self.np_playback_controls(theme, p, marker, prev, next, cx)
            .block_mouse_except_scroll()
    }

    /// The page for media that was not recognized: its name, the player, and how to pick the anime.
    fn np_unrecognized(
        &mut self,
        theme: &Theme,
        p: &Playing,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let head = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(layout::SPACE_LG))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Not recognized"),
            )
            .child(
                outline(theme, "Search AniList")
                    .flex_none()
                    .id("np-page-search-more")
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(NowPlayingEvent::SearchForMore);
                    })),
            );
        let content = div()
            .w_full()
            .max_w(px(COLUMN_W + 2.0 * layout::PAGE_GUTTER))
            .mx_auto()
            .px(px(layout::PAGE_GUTTER))
            .py(px(layout::SPACE_3XL))
            .flex()
            .flex_col()
            .gap(px(layout::SPACE_LG))
            .child(head)
            .child(
                div()
                    .font_family(MONO_FONT)
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(p.name.clone())),
            )
            .child(self.np_playback_controls(theme, p, None, None, None, cx))
            .child(self.np_candidates(theme, cx));
        seiton_ui::scroll::scroll_column("np-scroll", &self.scroll, content).into_any_element()
    }

    /// Playback seek bar and transport controls while mpv has the file open.
    fn np_playback_controls(
        &self,
        theme: &Theme,
        p: &Playing,
        marker: Option<u8>,
        prev: Option<(AnimeId, u32)>,
        next: Option<(AnimeId, u32)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let bar = p
            .position
            .filter(|(_, d)| *d > 0.0)
            .map(|(t, d)| self.np_seek_bar(theme, p, t, d, marker, cx));
        let can_seek = p.position.is_some_and(|(_, d)| d > 0.0);
        let controls = self.np_transport_row(theme, p.paused, can_seek, prev, next, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(layout::SPACE_SM))
            .children(bar)
            .child(controls)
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
            .h(px(SEEK_TRACK))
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
                    .text_size(ui_size(layout::TEXT_FIELD))
                    .text_color(theme.text_muted)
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
                    icon_button_sized(theme, glyph, true, CTRL_SIDE, CTRL_ICON)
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

        let back_btn = icon_button_sized(theme, Icon::SeekBack, can_seek, CTRL_SIDE, CTRL_ICON)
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
            .child(icon(if paused { Icon::Play } else { Icon::Pause }).size(px(24.0)))
            .tooltip(text_tooltip(if paused { "Play" } else { "Pause" }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.read(cx).set_paused(want_paused);
            }));

        let fwd_btn = icon_button_sized(theme, Icon::SeekForward, can_seek, CTRL_SIDE, CTRL_ICON)
            .id("np-page-fwd-10")
            .tooltip(text_tooltip("Forward 10s"))
            .when(can_seek, |el| {
                el.on_click(cx.listener(|this, _, _, cx| this.step_seek(SEEK_STEP_SECS, cx)))
            });

        let close = icon_button_sized(theme, Icon::Close, true, CTRL_SIDE, CTRL_ICON)
            // The icon lines up with the bar above it.
            .mr(px((CTRL_ICON - CTRL_SIDE) / 2.0))
            .id("np-page-close-player")
            .tooltip(text_tooltip("Close player"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |s, cx| s.stop_watching(cx));
            }));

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

fn at(p: Point<Pixels>) -> (f32, f32) {
    (f32::from(p.x), f32::from(p.y))
}

fn card_key(n: u32) -> SharedString {
    format!("np-ep-{n}").into()
}

fn ring_key(n: u32) -> SharedString {
    format!("np-ring-{n}").into()
}

/// gpui only notices the end of a hover when the pointer moves, not when the card slides away.
fn hover_ends(n: u32, at: Place, page: Point<Pixels>, window: &Window, cx: &mut App) {
    let pointer = window.mouse_position() - page;
    let (x, y) = (f32::from(pointer.x) - at.x, f32::from(pointer.y) - at.y);
    let over = (0.0..at.w).contains(&x) && (0.0..at.w * ART_ASPECT).contains(&y);
    let reduced = cx.reduce_motion();
    let fades = cx.default_global::<HoverFades>();
    if !over {
        fades.set(card_key(n), false, reduced);
    }
    fades.set(ring_key(n), false, reduced);
}

/// Cuts text off after `lines`. A clamp of one line cuts words that fit.
fn at_most<E: gpui::Styled>(el: E, lines: usize) -> E {
    if lines > 1 {
        el.line_clamp(lines).text_ellipsis()
    } else {
        el.truncate()
    }
}

/// Ghost button with bright text, for secondary actions.
fn outline(theme: &Theme, label: impl Into<SharedString>) -> Div {
    btn_ghost(theme, label).text_color(theme.text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_update_reads_plainly() {
        let text = |phase| update_text(phase, 9).map(|(_, t)| t);
        let is = |phase, words: &str| assert_eq!(text(phase).as_deref(), Some(words));
        is(Phase::Watching { percent: 85 }, "Updates at 85%");
        is(Phase::Committed, "Updated to episode 9");
        is(Phase::Cancelled, "Update cancelled");
        is(Phase::Denied(DenyReason::AlreadyWatched), "Already watched");
        is(
            Phase::Denied(DenyReason::OutsideLibrary),
            "Outside library folders",
        );
        // Closed, with nothing left to undo.
        assert_eq!(text(Phase::Idle), None);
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
        assert_eq!(skipped_text(11, 13).as_deref(), Some("Skips 12"));
        assert_eq!(skipped_text(11, 17).as_deref(), Some("Skips 12\u{2013}16"));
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
