//! Now Playing page (NAV-12, NP-01): one column that stays the same whatever happens: the name of
//! the anime, the episode in the middle of the carousel below it, the bar with how far that one
//! is, and one row of buttons. When the built-in player is active (#408, #414), the episode plays
//! directly inside this surface, expanding smoothly to full-window theater and morphing back down
//! into the carousel card at the ending.
//!
//! The page is its own view (#299): it asks the [`Shell`] for app-wide things (the anime page,
//! the search, off-list anime) through [`NowPlayingEvent`]s.

mod carousel;
mod player;
mod theater;
mod tracks;
mod wash;
mod watched;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, CursorStyle, DispatchPhase, Div, Entity,
    EventEmitter, FocusHandle, FontWeight, Hsla, InteractiveElement as _, IntoElement, Keystroke,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point,
    Render, ScrollDelta, ScrollHandle, ScrollWheelEvent, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, TextRun, Window, black, canvas, div,
    prelude::FluentBuilder as _, px,
};
use seiton_core::episodes::{Airing, airing, episode_count};
use seiton_core::{Anime, AnimeId, FuzzyDate, ListStatus, RelationType};
use seiton_mapping::AnimeMapping;
use seiton_ui::cut_text::cut_text;
use seiton_ui::episode::{ART_RADIUS, CardMark, CarouselCardModel, EpisodeArt, carousel_card};
use seiton_ui::focus;
use seiton_ui::frost::sides_faded;
use seiton_ui::motion::fade_quick;
use seiton_ui::theme::{Theme, layout, mix};
use seiton_ui::typography::ui_size;
use seiton_ui::video::video_view;

use self::carousel::{About, Centre, Go, Place, Stage, two_lines};
use self::player::{PendingSeek, SEEK_STEP_SECS, SeekDrag, SeekHover};
use self::wash::Wash;
use self::watched::{Bar, Standing, is_shown};
use super::anime_episodes::{episode_caption, episode_ref};
use super::anime_item::{Collections, ItemHost, Step};
use super::cards::CardHost as _;
use super::releases::EpisodeRef;
use super::schedule::strip::Strip;
use super::slider::Slot;
use crate::actions::{
    PLAYER_CONTEXT, PlayerSeekBack, PlayerSeekForward, PlayerStop, PlayerToggleFullscreen,
    PlayerToggleMute, PlayerTogglePause, PlayerVolumeDown, PlayerVolumeUp,
};
use crate::episode_downloads::{EpisodeClick, EpisodeOffer};
use crate::player_runtime::PendingStep;
use crate::playing::Recognized;
use crate::shell::{ContextMenu, Shell};
use crate::state::AppState;
use crate::stills::{EpisodeImage, anime_image, episode_image};

/// How many anime an unrecognized file can choose from (NP-12).
const CANDIDATES: usize = 10;
/// Width of the player, and the most of the line above the carousel.
pub(super) const COLUMN_W: f32 = 720.0;
/// A card beside the middle under the pointer.
const HOVER_OPACITY: f32 = 0.85;
/// A sideways scroll of this much at once is a notch of a wheel: one episode.
const NOTCH: f32 = 60.0;
/// Between two notches, so one turn of the wheel is not five episodes.
const NOTCH_PAUSE: Duration = Duration::from_millis(70);
/// The fingers have left the touchpad: the carousel comes to rest on an episode.
const PAN_IDLE: Duration = Duration::from_millis(130);
/// Hide theater controls after this much pointer inactivity while playing (#408).
const IDLE_HIDE: Duration = Duration::from_millis(2500);
/// Up / Down arrow volume step in percent (#408).
const VOLUME_STEP: f64 = 5.0;

/// An episode, and where its releases open.
type ReleaseAnchor = (EpisodeRef, Bounds<Pixels>);

type MediaKey = Option<(Option<String>, Option<String>)>;

/// What the page shows, read from the state once per frame.
#[derive(Clone)]
struct Playing {
    /// mpv has the file open and it is not over: the player controls are there.
    live: bool,
    /// mpv still has it open, also at its end.
    open: bool,
    paused: bool,
    /// Built-in player is waiting for the first frame of a stream (#400, #401).
    buffering: bool,
    recognized: Option<Recognized>,
    position: Option<(f64, f64)>,
    media: MediaKey,
    /// File name, else mpv's media title.
    name: String,
    /// The countdown waits for the window to be looked at.
    waits: bool,
    standing: Standing,
    /// Seconds left of the countdown, and how far it is.
    starts: Option<(u64, f32)>,
}

impl Playing {
    /// Whether `n` is in the file that plays, or that is over.
    fn is_current(&self, n: u32) -> bool {
        let (first, last) = self.standing.episodes;
        (first..=last).contains(&n)
    }
}

/// Sequel anime shown as the next carousel card after the final episode (#417).
#[derive(Clone)]
struct SequelCard {
    id: AnimeId,
    title: SharedString,
    date: Option<String>,
    on_list: bool,
    anime: Option<Anime>,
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
    /// Sequel card appended at `episodes.1 + 1` once the finale ends (#417).
    sequel: Option<SequelCard>,
}

impl Show {
    fn meta(&self, n: u32) -> Option<&seiton_mapping::EpisodeMeta> {
        self.mapping.as_deref()?.episode(n)
    }

    /// Slot index of the sequel card when present.
    fn sequel_slot(&self) -> Option<u32> {
        self.sequel.as_ref().map(|_| self.episodes.1 + 1)
    }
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

/// What a card of the carousel shows.
struct Face {
    tag: SharedString,
    mark: Option<CardMark>,
    art: EpisodeArt,
    missing: bool,
    /// A click on it in the middle does something.
    acts: bool,
    /// Built-in player is actively rendering video frames for this episode card (#413).
    live_video: bool,
}

/// The parts of the page around the carousel.
struct Column {
    head: AnyElement,
    cards: AnyElement,
    bar: Bar,
    /// Where on the bar the episode is marked by itself, in percent.
    mark: Option<u8>,
    /// What the bar and the buttons are about: what plays, or the other episode in the middle.
    about: Playing,
    /// At the left of the buttons.
    left: Option<AnyElement>,
    /// Over the foot of the page.
    foot: Option<AnyElement>,
    /// The score, after the last episode (#417).
    score: Option<AnyElement>,
    buttons: Div,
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
    pub(super) state: Entity<AppState>,
    pub(super) focus: FocusHandle,
    /// The Shell's page scroll, shared so its Back/Forward scroll restore (UX.md N3) covers
    /// this page.
    scroll: ScrollHandle,
    /// AniZip episodes of the anime playing (`None` while loading or when there is no mapping).
    mapping: Option<(AnimeId, Option<Arc<AnimeMapping>>)>,
    /// The anime an unrecognized file can be, best first.
    candidates: Option<(MediaKey, Vec<(AnimeId, SharedString)>)>,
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
    wash: Wash,
    /// The page in the window, measured while painting.
    page: Rc<Cell<Bounds<Pixels>>>,
    /// The card of an episode without a file: its releases open below it.
    anchor: Rc<RefCell<Option<ReleaseAnchor>>>,
    /// Bounds of the playback seek bar, recorded on paint.
    seek_slot: Slot,
    /// Active drag on the playback seek bar.
    seek_drag: Option<SeekDrag>,
    /// Active hover on the playback seek bar (timestamp + chapter preview).
    seek_hover: Option<SeekHover>,
    /// Last seek sent to mpv, held until mpv reports the new position.
    pending_seek: Option<PendingSeek>,
    /// Interactive volume slider state (shared by docked & theater).
    vol_slot: Slot,
    vol_dragging: bool,
    /// Frosted Tracks popover (Subtitles + Audio) open state (#409).
    tracks_open: bool,
    /// Finale score dropdown open state (#417).
    score_open: bool,
    /// Anime whose finale score was shown/edited this session so picking a score keeps it visible.
    finale_score_shown: Option<AnimeId>,
    /// Theater idle-hide pointer timer (#408).
    last_activity: Instant,
    activity_gen: u64,
    /// Where the pointer was. Windows also reports moves of a pointer that stands still.
    pointer: Point<Pixels>,
    /// When the pointer was last asked to go.
    pointer_hidden: Option<Instant>,
    titlebar_drag: bool,
    /// Screen bounds of the center carousel card, measured on paint for theater <-> carousel
    /// morph animations.
    center_card_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// True while `Shell` draws the morphing/theater video layer above the center card slot.
    hide_center_video: bool,
    /// From the bottom of the bar to the card, for what floats in the card's lower corners.
    card_above: Pixels,
    /// Episode that already auto-docked into the carousel on its ending chapter / EOF (#414).
    ending_docked: Option<(AnimeId, u32)>,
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
        cx.observe(&state, |this, _, cx| {
            this.check_auto_dock(cx);
            cx.notify();
        })
        .detach();
        cx.subscribe(&state, |this, _, _: &crate::playing::PlaybackTick, cx| {
            this.check_auto_dock(cx);
            cx.notify();
        })
        .detach();
        cx.subscribe(
            &state,
            |_, state, _: &crate::player_runtime::VideoFrameTick, cx| {
                if state.read(cx).builtin.active {
                    cx.notify();
                }
            },
        )
        .detach();
        cx.subscribe(
            &state,
            |_, _, _: &crate::stills::EpisodeImagesChanged, cx| cx.notify(),
        )
        .detach();
        Self {
            state,
            focus: cx.focus_handle(),
            scroll,
            mapping: None,
            candidates: None,
            items: Collections::default(),
            menu_anime: None,
            strip: Strip::new(),
            centre: Centre::default(),
            notch: None,
            settle_at: None,
            wash: Wash::default(),
            page: Rc::default(),
            anchor: Rc::default(),
            seek_slot: Slot::default(),
            seek_drag: None,
            seek_hover: None,
            pending_seek: None,
            vol_slot: Slot::default(),
            vol_dragging: false,
            tracks_open: false,
            score_open: false,
            finale_score_shown: None,
            last_activity: Instant::now(),
            activity_gen: 0,
            pointer: Point::default(),
            pointer_hidden: None,
            titlebar_drag: false,
            center_card_bounds: Rc::new(Cell::new(Bounds::default())),
            hide_center_video: false,
            card_above: px(0.0),
            ending_docked: None,
        }
    }

    /// Auto-dock from theater into the carousel ONLY on a real Ending chapter (without a
    /// post-credits scene still to skip to) or at end of file (#414).
    fn check_auto_dock(&mut self, cx: &mut Context<Self>) {
        if self.seek_drag.is_some() {
            return;
        }
        let should_dock = {
            let s = self.state.read(cx);
            if !s.builtin.active || !s.builtin.theater {
                return;
            }
            // The next file is opening: its chapters can be there before the old position is gone.
            if s.now.started.is_some() {
                return;
            }
            let Some(rec) = s.now.recognized.as_ref() else {
                return;
            };
            let key = (rec.anime_id, rec.number);
            let (pos, dur) = s.now.position.unwrap_or((0.0, 0.0));
            let ending_at = seiton_player::ending_chapter_start(&s.builtin.chapters, dur);
            if let Some(start) = ending_at
                && pos < (start - 2.0).max(0.0)
                && self.ending_docked == Some(key)
            {
                self.ending_docked = None;
            }
            if !s.now.at_end && ending_at.is_none() && self.ending_docked == Some(key) {
                self.ending_docked = None;
            }
            let skip_seg = seiton_player::active_skip(&s.builtin.chapters, pos, dur);
            let ending_has_post_credits = matches!(
                skip_seg,
                Some(seg) if seg.kind == seiton_player::SkipKind::Ending && seg.end < dur - 1.5
            );
            let trigger = s.now.at_end
                || ending_at.is_some_and(|start| !ending_has_post_credits && pos >= start);
            if trigger && self.ending_docked != Some(key) {
                self.ending_docked = Some(key);
                true
            } else {
                false
            }
        };
        if should_dock {
            self.tracks_open = false;
            self.score_open = false;
            let state = self.state.clone();
            cx.defer(move |cx| {
                state.update(cx, |s, cx| s.dock_player(cx));
            });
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

    pub(super) fn open_details(&mut self, id: AnimeId, cx: &mut Context<Self>) {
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
    pub(crate) fn opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.centre.forget();
        self.candidates = None;
        self.wash = Wash::default();
        self.settle_at = None;
        self.tracks_open = false;
        self.score_open = false;
        self.seek_drag = None;
        self.vol_dragging = false;
        self.bump_activity(cx);
        if self.state.read(cx).builtin.is_on() {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    /// Focus Now Playing's player key context when expanding into or docking from theater.
    pub(crate) fn focus_player(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tracks_open = false;
        self.score_open = false;
        self.seek_drag = None;
        self.vol_dragging = false;
        self.bump_activity(cx);
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Close any open popover inside Now Playing (Tracks menu or Finale score dropdown) on Esc.
    pub(crate) fn close_popovers(&mut self, cx: &mut Context<Self>) -> bool {
        if self.tracks_open || self.score_open {
            self.tracks_open = false;
            self.score_open = false;
            cx.notify();
            return true;
        }
        false
    }

    /// Record pointer or keyboard activity so theater controls stay visible for [`IDLE_HIDE`].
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

    /// The pointer moved, or a system says so: whether it did.
    pub(super) fn pointer_moved(&mut self, to: Point<Pixels>) -> bool {
        std::mem::replace(&mut self.pointer, to) != to
    }

    /// The pointer goes along with the controls. It is back at its next move.
    pub(super) fn hide_pointer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Something may bring it back without a move: asked again, but not for every frame.
        const AGAIN: Duration = Duration::from_millis(500);
        if !cx.is_cursor_visible()
            || !window.is_window_active()
            || !window.is_window_hovered()
            || self.pointer_hidden.is_some_and(|at| at.elapsed() < AGAIN)
        {
            return;
        }
        self.pointer_hidden = Some(Instant::now());
        // gpui hides it for typing only, and has no call for it: a key that types nothing.
        window.defer(cx, |window, cx| {
            window.dispatch_keystroke(
                Keystroke {
                    key: "f35".into(),
                    key_char: Some(String::new()),
                    ..Default::default()
                },
                cx,
            );
        });
    }

    /// Whether theater top and bottom bars should be visible right now.
    pub(super) fn controls_visible(&self, paused_or_buffering: bool) -> bool {
        paused_or_buffering
            || self.tracks_open
            || self.score_open
            || self.seek_drag.is_some()
            || self.vol_dragging
            || self.last_activity.elapsed() < IDLE_HIDE
    }

    /// Hide the live video (and still art) inside the center card while `Shell` paints the
    /// morphing/theater video layer on top.
    pub(crate) fn set_hide_center_video(&mut self, hide: bool, cx: &mut Context<Self>) {
        if self.hide_center_video != hide {
            self.hide_center_video = hide;
            cx.notify();
        }
    }

    /// Attach unified built-in player keyboard shortcuts (`Space`, arrows, `M`, `F`, `Q`) to both
    /// docked Now Playing and the theater overlay (#408).
    pub(super) fn with_player_actions(
        &self,
        el: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let on = self.state.read(cx).builtin.is_on();
        el.when(on, |el| {
            el.key_context(PLAYER_CONTEXT)
                .track_focus(&self.focus)
                .on_action(cx.listener(|this, _: &PlayerTogglePause, _, cx| {
                    this.state.read(cx).builtin_toggle_pause();
                    this.bump_activity(cx);
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &PlayerSeekBack, _, cx| {
                    let p = this.playing(cx);
                    let live = p.live && !this.is_elsewhere(&p, cx);
                    if live {
                        this.step_seek(-SEEK_STEP_SECS, cx);
                    } else {
                        this.key(Step::Left, cx);
                    }
                    this.bump_activity(cx);
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &PlayerSeekForward, _, cx| {
                    let p = this.playing(cx);
                    let live = p.live && !this.is_elsewhere(&p, cx);
                    if live {
                        this.step_seek(SEEK_STEP_SECS, cx);
                    } else {
                        this.key(Step::Right, cx);
                    }
                    this.bump_activity(cx);
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &PlayerVolumeUp, _, cx| {
                    let next = this.state.read(cx).builtin.volume + VOLUME_STEP;
                    this.state
                        .update(cx, |s, cx| s.builtin_set_volume(next, true, cx));
                    this.bump_activity(cx);
                }))
                .on_action(cx.listener(|this, _: &PlayerVolumeDown, _, cx| {
                    let next = this.state.read(cx).builtin.volume - VOLUME_STEP;
                    this.state
                        .update(cx, |s, cx| s.builtin_set_volume(next, true, cx));
                    this.bump_activity(cx);
                }))
                .on_action(cx.listener(|this, _: &PlayerToggleMute, _, cx| {
                    this.state.update(cx, |s, cx| s.builtin_toggle_mute(cx));
                    this.bump_activity(cx);
                }))
                .on_action(cx.listener(|this, _: &PlayerToggleFullscreen, _, cx| {
                    let full = this.state.read(cx).builtin.theater;
                    this.set_fullscreen(!full, cx);
                }))
                .on_action(cx.listener(|this, _: &PlayerStop, _, cx| {
                    this.tracks_open = false;
                    this.score_open = false;
                    this.state.update(cx, |s, cx| s.stop_builtin_player(cx));
                }))
        })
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
        // The update is gone 30 seconds after mpv closed; the episode stays.
        let recognized = now
            .recognized
            .clone()
            .or_else(|| Some(done.as_ref()?.recognized.clone()));
        let numbers = match (&done, now.session.episode()) {
            (Some(done), _) => done.numbers.as_slice(),
            (None, Some(e)) => e.numbers.as_slice(),
            (None, None) => &[],
        };
        let n = recognized.as_ref().map_or(0, |r| r.number);
        let first = numbers.iter().copied().filter(|n| *n > 0).min();
        let entry = recognized
            .as_ref()
            .and_then(|r| Some(&state.row(r.anime_id)?.entry));
        let at = Instant::now();
        let left = now.countdown.seconds_left(at);
        // With reduced motion the bar goes on with the seconds.
        let far = match left {
            Some(left) if cx.reduce_motion() => {
                let all = seiton_player::countdown::LENGTH.as_secs() as f32;
                Some(1.0 - left as f32 / all)
            }
            _ => now.countdown.progress(at),
        };
        let buffering = state.builtin.pending_stream.is_some()
            || (state.builtin.active
                && state.builtin.stream.is_some()
                && state.builtin.surface.frame().is_none());
        let open = now.media.is_some() || buffering;
        Playing {
            // Seeking back from the end in mpv brings the controls back.
            live: open && done.is_none() && !buffering,
            open,
            paused: now.paused,
            buffering,
            waits: now.countdown.is_on() && left.is_none(),
            standing: Standing {
                phase: now.phase(),
                episodes: (first.unwrap_or(n), n),
                total: recognized.as_ref().and_then(|r| r.total),
                progress: entry.map_or(0, |e| e.progress),
                completed: entry.is_some_and(|e| e.status == ListStatus::Completed),
                over: done.is_some(),
                undo: now.commit_undo.is_some(),
            },
            recognized,
            position: now.position,
            media: now.media.clone(),
            name,
            starts: left.zip(far),
        }
    }

    /// Buffering progress bar used in both docked and theater modes when starting a stream.
    fn buffering_bar(&self, cx: &App) -> Bar {
        let s = self.state.read(cx);
        if let Some(st) = s.builtin.stream.as_ref() {
            let transfer = (s.torrent.builtin_transfers.iter()).find(|t| t.hash == st.hash);
            let speed = st.stats.speed_bps;
            let peers = st.stats.live_peers;
            let text = if let Some(error) = transfer.and_then(|t| t.error.clone()) {
                error
            } else if speed > 0 {
                let mb = speed as f64 / 1_048_576.0;
                let rate = if mb >= 1.0 {
                    format!("{mb:.1} MB/s")
                } else {
                    format!("{} KB/s", speed / 1024)
                };
                format!("Buffering \u{b7} {rate} \u{b7} {peers} peers")
            } else if peers > 0 {
                format!("Buffering \u{b7} {peers} peers")
            } else {
                "Connecting".into()
            };
            let done = (st.stats.total_bytes > 0).then(|| {
                (st.stats.downloaded_bytes as f32 / st.stats.total_bytes as f32).clamp(0.0, 1.0)
            });
            Bar::Download { text, done }
        } else {
            let step = s.builtin.pending_stream.map(|p| p.step);
            Bar::Download {
                text: match step {
                    Some(PendingStep::Searching) => "Searching",
                    Some(PendingStep::Pick) => "Pick a release",
                    Some(PendingStep::Connecting) | None => "Connecting",
                }
                .into(),
                done: None,
            }
        }
    }

    /// True once the final episode has finished (shows the native score dropdown & sequel card).
    fn at_finale_end(p: &Playing) -> bool {
        let Some(total) = p.standing.total else {
            return false;
        };
        if p.standing.episodes.1 < total {
            return false;
        }
        p.standing.over
            || (p.standing.completed && p.standing.phase == seiton_player::Phase::Committed)
            || (p
                .position
                .is_some_and(|(at, of)| of > 1.0 && at >= of - 0.5 && p.paused))
    }

    /// The score to give at the end of the last episode (#417).
    fn finale_score_button(
        &mut self,
        theme: &Theme,
        p: &Playing,
        show: &Show,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !Self::at_finale_end(p) {
            return None;
        }
        let current_score = self
            .state
            .read(cx)
            .row(show.id)
            .map_or(0, |r| r.entry.score);
        // #417: skip when already scored and there is no sequel (unless the user just scored it).
        if current_score > 0 && show.sequel.is_none() && self.finale_score_shown != Some(show.id) {
            return None;
        }
        self.finale_score_shown = Some(show.id);
        Some(self.np_score_select(theme, show.id, current_score, cx))
    }

    /// The whole page; drawn without the usual title header, like the anime page.
    fn page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        self.state.update(cx, |s, cx| s.poll_transfers(cx));
        self.anchor.take();
        let p = self.playing(cx);
        self.forget_old_seeks(&p);
        if p.recognized.is_none() && !p.open {
            return div().into_any_element();
        }
        let page = div()
            .id("np-page")
            .relative()
            .size_full()
            .overflow_hidden()
            .child(self.measured(cx));
        let page = self.with_player_actions(page, cx);
        let w = f32::from(self.page.get().size.width);
        if w <= 0.0 {
            return page.into_any_element();
        }
        let stage = Stage::new(w, f32::from(window.viewport_size().width));
        let c = match p.recognized.clone() {
            Some(r) => self.np_episodes(&theme, &p, &r, &stage, window, cx),
            None => self.np_candidates(&theme, &p, &stage, window, cx),
        };
        let (above, below, gap) = if stage.wide {
            (32.0, 36.0, 20.0)
        } else {
            (20.0, 20.0, layout::SPACE_MD)
        };
        self.card_above = ui_size(player::BAR_ROW).to_pixels(window.rem_size()) + px(below);
        let player = div()
            .w_full()
            .max_w(px(COLUMN_W + 2.0 * layout::SPACE_XL))
            .mx_auto()
            .px(px(layout::SPACE_XL))
            .flex()
            .flex_col()
            .gap(px(gap))
            .child(self.np_bar(&theme, &c.about, &c.bar, c.mark, cx))
            .child(self.np_controls(&theme, &theme, &c.about, c.left, c.buttons, cx));
        let corner = self
            .np_corner(&theme, &p, c.score, cx)
            .absolute()
            .top(px(layout::SPACE_LG))
            .right(px(layout::SPACE_LG));
        let column = div()
            .relative()
            .w_full()
            .min_h_full()
            .py(px(layout::SPACE_LG))
            .flex()
            .flex_col()
            .justify_center()
            .child(c.head)
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(stage.card_h))
                    .flex_none()
                    .mt(px(above))
                    .mb(px(below))
                    .child(c.cards),
            )
            .child(player);
        page.child(self.wash.layer(theme.panel(), cx.reduce_motion()))
            .child(seiton_ui::scroll::scroll_column(
                "np-scroll",
                &self.scroll,
                column,
            ))
            .child(corner)
            .children(c.foot)
            .into_any_element()
    }

    // ---- what plays, and its episodes (NP-01) ----------------------------------------------

    fn np_episodes(
        &mut self,
        theme: &Theme,
        p: &Playing,
        r: &Recognized,
        stage: &Stage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Column {
        self.want_anime([r.anime_id], cx);
        let show = self.show(p, r, cx);
        if let Some(seq) = show.sequel.as_ref() {
            self.want_anime([seq.id], cx);
        }
        let strip_range = match show.sequel_slot() {
            Some(slot) => (show.episodes.0, slot),
            None => show.episodes,
        };
        let centre = About {
            n: r.number,
            next: self.np_next(&show, p, cx),
            waits: p.waits,
        };
        let counts = p.starts.is_some();
        self.move_strip(
            show.id,
            strip_range,
            centre.centre(),
            stage,
            counts,
            window,
            cx,
        );
        let mid_slot = self.strip.day().max(0) as u32;
        let on_sequel = show
            .sequel_slot()
            .is_some_and(|slot| mid_slot == slot)
            .then(|| show.sequel.clone())
            .flatten();

        let elsewhere = self.is_elsewhere(p, cx);
        let about = if elsewhere {
            Playing {
                live: false,
                buffering: false,
                ..p.clone()
            }
        } else {
            p.clone()
        };

        let (head, bar, buttons) = if let Some(seq) = on_sequel.as_ref() {
            if !self.strip.is_rushing() {
                let bg = seq
                    .anime
                    .as_ref()
                    .and_then(|a| anime_image(&self.state, a, true, cx));
                self.wash.show(bg);
            }
            let seq_id = seq.id;
            let name = np_name(&seq.title, stage, window)
                .hover(|s| s.underline())
                .child(cut_text(seq.title.clone()));
            let name = Self::item_events(
                seiton_ui::anime::with_preview(name, Some(self.preview_fn(seq_id, cx))),
                seq_id,
                super::anime_item::ItemScope::Plain,
                cx,
            );
            let sub = seq.date.clone().map(SharedString::from);
            (
                np_head(theme, name, mid_slot, Some("Sequel".into()), sub, cx),
                Bar::Empty,
                self.np_buttons(theme, &about, None, Some(seq), cx),
            )
        } else {
            let mid = self.episode(&show, p, mid_slot, cx);
            if !self.strip.is_rushing() {
                self.wash.show(self.np_image(&show, &mid, true, cx));
            }
            let lead = (mid.n > 0).then(|| format!("Episode {}", mid.n));
            let id = r.anime_id;
            let name = np_name(&r.title, stage, window)
                .hover(|s| s.underline())
                .child(cut_text(r.title.clone()));
            // #109: the shared click rules (open, right-click menu, drag) and hover preview.
            let name = Self::item_events(
                seiton_ui::anime::with_preview(name, Some(self.preview_fn(id, cx))),
                id,
                super::anime_item::ItemScope::Plain,
                cx,
            );
            let title = np_title(p, &show, mid.n);
            let download = mid.offer.download.as_ref();
            let bar = if about.buffering {
                self.buffering_bar(cx)
            } else {
                Bar::of(about.live, about.position, about.starts, download)
            };
            (
                np_head(theme, name, mid.n, lead, title, cx),
                bar,
                self.np_buttons(theme, &about, Some((&show, &mid)), None, cx),
            )
        };
        let score = self.finale_score_button(theme, p, &show, cx);
        let foot = elsewhere.then(|| self.np_mini(theme, p, &show, cx));
        Column {
            head,
            cards: self.np_cards(theme, stage, strip_range, window, cx, |this, n, cx| {
                if show.sequel_slot() == Some(n)
                    && let Some(seq) = show.sequel.as_ref()
                {
                    this.np_sequel_face(seq, cx)
                } else {
                    this.np_face(p, &show, n, cx)
                }
            }),
            bar,
            mark: p.standing.marked_at().filter(|_| !elsewhere),
            about,
            left: None,
            foot,
            score,
            buttons,
        }
    }

    /// Whether an episode plays while the carousel is at another one: the bar and the buttons are
    /// about that one then. On its way back it already counts as there.
    fn is_elsewhere(&self, p: &Playing, cx: &App) -> bool {
        let at = [self.strip.day(), self.strip.heading()];
        (p.live || p.buffering)
            && p.recognized.is_some()
            && !self.state.read(cx).builtin.theater
            && !at.iter().any(|d| p.is_current((*d).max(0) as u32))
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
        let progress = p.standing.progress;
        let (available, away) = state
            .library()
            .map_or_else(Default::default, |l| (l.episodes(id).to_vec(), l.away(id)));
        let known = mapping.as_ref().map_or(0, |m| m.main_episode_count());
        let known = known.max(available.iter().copied().max().unwrap_or(0));
        let count = anime
            .as_ref()
            .map_or(known, |a| episode_count(a, progress, known));
        let sequel = Self::at_finale_end(p)
            .then(|| {
                let a = anime.as_ref()?;
                let rel = a
                    .relations
                    .iter()
                    .find(|rel| rel.relation_type == RelationType::Sequel)?;
                let seq_anime = state.anime(rel.id).cloned();
                let title: SharedString = seq_anime
                    .as_ref()
                    .map(|a| state.title_of(a))
                    .unwrap_or_else(|| {
                        if rel.title.is_empty() {
                            format!("Anime #{}", rel.id).into()
                        } else {
                            rel.title.clone().into()
                        }
                    });
                let date = seq_anime.as_ref().and_then(sequel_date);
                let on_list = state.row(rel.id).is_some();
                Some(SequelCard {
                    id: rel.id,
                    title,
                    date,
                    on_list,
                    anime: seq_anime,
                })
            })
            .flatten();
        Show {
            id,
            anime,
            mapping,
            episodes: match r.number {
                0 => (0, 0),
                n => (1, count.max(n)),
            },
            progress,
            available,
            away,
            today: AppState::today(),
            sequel,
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

    /// The one after the episode that is over: to play, download, or add the sequel.
    fn np_next(&self, show: &Show, p: &Playing, cx: &App) -> Option<u32> {
        let n = p.standing.episodes.1 + 1;
        if p.standing.over
            && show.sequel_slot() == Some(n)
            && show.sequel.as_ref().is_some_and(|s| !s.on_list)
        {
            return Some(n);
        }
        let there = p.standing.over && n > 1 && n <= show.episodes.1;
        let e = there.then(|| self.episode(show, p, n, cx))?;
        (e.file || !matches!(e.aired, Airing::Upcoming { .. })).then_some(n)
    }

    fn np_sequel_face(&self, seq: &SequelCard, cx: &mut Context<Self>) -> Face {
        let art = seq
            .anime
            .as_ref()
            .and_then(|a| anime_image(&self.state, a, false, cx))
            .map_or(EpisodeArt::Empty, EpisodeArt::Still);
        Face {
            tag: "Sequel".into(),
            mark: None,
            art,
            missing: false,
            acts: true,
            live_video: false,
        }
    }

    fn np_face(&self, p: &Playing, show: &Show, n: u32, cx: &mut Context<Self>) -> Face {
        let e = self.episode(show, p, n, cx);
        let plays = p.live && e.current;
        let missing = e.missing();
        let mid = self.strip.day() == n as i32;
        let why = (missing && mid).then(|| missing_text(&e)).flatten();
        let live_video = (plays || (p.buffering && e.current)) && {
            let s = self.state.read(cx);
            s.builtin.active && s.builtin.surface.frame().is_some()
        };
        Face {
            // Hide the number badge over live video so it never overlaps subtitles; the heading
            // above the card already shows the episode number.
            tag: if live_video {
                SharedString::default()
            } else {
                match (n, why) {
                    (0, _) => SharedString::default(),
                    (n, Some(why)) => format!("{n} \u{b7} {why}").into(),
                    (n, None) => n.to_string().into(),
                }
            },
            mark: if live_video {
                None
            } else if plays {
                Some(CardMark::Playing)
            } else {
                (n > 0 && n <= show.progress).then_some(CardMark::Watched)
            },
            art: self
                .np_image(show, &e, false, cx)
                .map_or(EpisodeArt::Empty, EpisodeArt::Still),
            missing,
            acts: live_video || (!plays && e.offer.click != EpisodeClick::Nothing),
            live_video,
        }
    }

    /// The picture of an episode: a frame of its file, the still, or the anime's own. `wash`: the
    /// blurred copy for behind the page.
    fn np_image(
        &self,
        show: &Show,
        e: &Episode,
        wash: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::ImageSource> {
        let unseen = !e.current && e.n > show.progress;
        let look = &self.state.read(cx).settings.appearance;
        let still = EpisodeImage {
            id: show.id,
            n: e.n,
            still_url: show
                .meta(e.n)
                .and_then(|m| m.image.as_deref())
                .filter(|u| !u.is_empty()),
            has_file: e.file,
            blur: wash || (look.blur_unwatched_stills && unseen),
            large: true,
        };
        episode_image(&self.state, still, cx)
            .or_else(|| anime_image(&self.state, show.anime.as_ref()?, wash, cx))
    }

    // ---- a file that was not recognized (NP-12) --------------------------------------------

    fn np_candidates(
        &mut self,
        theme: &Theme,
        p: &Playing,
        stage: &Stage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Column {
        if !matches!(&self.candidates, Some((of, _)) if *of == p.media) {
            let found = self
                .state
                .update(cx, |s, _| s.unrecognized_candidates(CANDIDATES));
            let found = found.into_iter().map(|(id, title, _)| (id, title));
            self.candidates = Some((p.media.clone(), found.collect()));
            self.centre.forget();
        }
        let found = self
            .candidates
            .as_ref()
            .map_or_else(Vec::new, |c| c.1.clone());
        self.want_anime(found.iter().map(|c| c.0), cx);
        // Without any, one plain card.
        let range = (0, found.len().saturating_sub(1) as u32);
        self.move_strip(AnimeId(0), range, 0, stage, false, window, cx);
        let image = |this: &Self, n: usize, blur, cx: &mut Context<Self>| {
            let anime = this.state.read(cx).anime(found.get(n)?.0).cloned()?;
            anime_image(&this.state, &anime, blur, cx)
        };
        let mid = self.strip.day().max(0) as usize;
        if !self.strip.is_rushing() {
            self.wash.show(image(self, mid, true, cx));
        }
        const ASK: &str = "Which anime is this?";
        let name = np_name(ASK, stage, window).child(ASK);
        Column {
            head: np_head(theme, name, 0, None, Some(p.name.clone().into()), cx),
            cards: self.np_cards(theme, stage, range, window, cx, |this, n, cx| Face {
                tag: found
                    .get(n as usize)
                    .map_or_else(Default::default, |c| c.1.clone()),
                mark: None,
                art: image(this, n as usize, false, cx)
                    .map_or(EpisodeArt::Empty, EpisodeArt::Still),
                missing: false,
                acts: false,
                live_video: false,
            }),
            bar: Bar::of(true, p.position, None, None),
            mark: None,
            about: p.clone(),
            left: Some(self.np_choose(theme, found.get(mid).map(|c| c.0), cx)),
            foot: None,
            score: None,
            buttons: self.np_buttons(theme, p, None, None, cx),
        }
    }

    // ---- the carousel ----------------------------------------------------------------------

    fn np_cards(
        &self,
        theme: &Theme,
        stage: &Stage,
        (first, last): (u32, u32),
        window: &mut Window,
        cx: &mut Context<Self>,
        face: impl Fn(&Self, u32, &mut Context<Self>) -> Face,
    ) -> AnyElement {
        let (at, reach) = (self.strip.at(), stage.reach());
        let mut near: Vec<(u32, f32)> = (first..=last)
            .map(|n| (n, n as f32 - at))
            .filter(|(_, d)| d.abs() < reach)
            .collect();
        // The one in the middle is drawn last: its shadow falls on the others.
        near.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()));
        let cards: Vec<AnyElement> = near
            .into_iter()
            .map(|(n, d)| {
                let face = face(self, n, cx);
                self.np_card(theme, face, n, stage.place(d), window, cx)
            })
            .collect();
        let cards = div()
            .id("np-cards")
            .absolute()
            .inset_0()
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
        sides_faded(stage.fade(), cards).into_any_element()
    }

    fn np_card(
        &self,
        theme: &Theme,
        face: Face,
        n: u32,
        at: Place,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mid = self.strip.day() == n as i32;
        // The releases of an episode without a file open under its card.
        let anchor = (mid && face.missing).then(|| {
            let id = self.mapping.as_ref().map(|(id, _)| *id);
            let anime = id.and_then(|id| self.state.read(cx).anime(id));
            let (of, slot) = (anime.map(|a| episode_ref(a, n)), self.anchor.clone());
            canvas(
                move |at, _, _| {
                    slot.replace(of.map(|of| (of, at)));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
        });
        let model = CarouselCardModel {
            tag: face.tag,
            mark: face.mark,
            art: face.art,
            width: at.w,
            scale: at.scale,
            near: at.near,
            missing: face.missing,
            tag_right: at.number_right,
            tag_opacity: at.number_opacity,
        };
        // Record the exact screen bounds of the center carousel card so the theater <-> carousel
        // morph always starts and lands on the real card.
        let measure_mid = mid.then(|| {
            let slot = self.center_card_bounds.clone();
            canvas(
                move |at, _, _| {
                    slot.set(at);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
        });
        let live_video = face.live_video;
        let media = if live_video {
            if self.hide_center_video && mid {
                // Keep the slot clean black while the morphing video sits directly over it.
                Some(
                    div()
                        .size_full()
                        .rounded(px(ART_RADIUS))
                        .bg(black())
                        .into_any_element(),
                )
            } else {
                let (frame, dims, resize_cb) = {
                    let s = self.state.read(cx);
                    (
                        s.builtin.surface.frame(),
                        s.builtin.surface.dims(),
                        s.builtin.resize_callback(),
                    )
                };
                Some(
                    div()
                        .relative()
                        .size_full()
                        .child(video_view(frame, dims, ART_RADIUS, resize_cb))
                        .into_any_element(),
                )
            }
        } else {
            None
        };
        let card = carousel_card(theme, &model, media);
        let card = if mid && face.acts {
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
            .opacity(at.opacity)
            .children(measure_mid)
            .children(anchor)
            .when(!mid, |el| el.hover(|s| s.opacity(HOVER_OPACITY)))
            .when(!mid || face.acts, |el| {
                el.cursor_pointer()
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                        if this.strip.day() == n as i32 {
                            if live_video {
                                this.click_video(ev.click_count(), cx);
                            } else {
                                this.act(n, cx);
                            }
                        } else {
                            this.look_at(n, cx);
                        }
                    }))
            })
            .into_any_element()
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

    /// Bring the carousel to the card it belongs on when that changed, and move it on. `counts`:
    /// the countdown runs.
    #[allow(clippy::too_many_arguments)]
    fn move_strip(
        &mut self,
        id: AnimeId,
        (first, last): (u32, u32),
        to: u32,
        stage: &Stage,
        counts: bool,
        window: &mut Window,
        cx: &App,
    ) {
        let now = Instant::now();
        self.strip
            .set_range(stage.step(), first as i32, last as i32);
        match self.centre.follow(id, to) {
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
        // With reduced motion the countdown moves on each second.
        if moves || self.settle_at.is_some() || (counts && !reduced) {
            window.request_animation_frame();
        }
    }

    /// The user looks around: nothing starts by itself any more.
    fn browse(&mut self, cx: &mut Context<Self>) {
        self.settle_at = None;
        self.state.update(cx, |s, cx| s.stop_countdown(cx));
        cx.notify();
    }

    fn look_at(&mut self, n: u32, cx: &mut Context<Self>) {
        self.browse(cx);
        self.strip.glide(n as i32, Instant::now());
    }

    /// Play the episode in the middle, add the sequel, or download.
    fn act(&mut self, n: u32, cx: &mut Context<Self>) {
        let p = self.playing(cx);
        let Some(r) = p.recognized.clone() else {
            return;
        };
        let show = self.show(&p, &r, cx);
        if show.sequel_slot() == Some(n)
            && let Some(seq) = show.sequel.as_ref()
        {
            if seq.on_list {
                self.open_details(seq.id, cx);
            } else {
                let seq_id = seq.id;
                let anime = seq.anime.clone();
                self.state.update(cx, |s, cx| match anime {
                    Some(a) => s.add_to_list(&a, ListStatus::Planning, cx),
                    None => s.set_status(seq_id, ListStatus::Planning, cx),
                });
                cx.notify();
            }
            return;
        }
        let (id, e) = (show.id, self.episode(&show, &p, n, cx));
        match e.offer.click {
            EpisodeClick::Play => self.state.update(cx, |s, cx| s.play_episode(id, n, cx)),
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

/// Format a sequel's start date like the anime page ("29 Sep 2023", or season + year).
fn sequel_date(a: &Anime) -> Option<String> {
    if a.start_date.year > 0 {
        let formatted = a.start_date.display("");
        if !formatted.is_empty() {
            return Some(formatted);
        }
    }
    match (a.season, a.season_year) {
        (Some(s), Some(y)) => Some(format!("{s} {y}")),
        (None, Some(y)) => Some(y.to_string()),
        _ => None,
    }
}

/// Why episode `e` cannot play, unless the bar tells how its download is getting on.
fn missing_text(e: &Episode) -> Option<SharedString> {
    if e.away && !e.file {
        return Some("Drive offline".into());
    }
    match e.offer.download.as_ref().filter(|d| is_shown(d)) {
        Some(_) => None,
        None if matches!(e.aired, Airing::Upcoming { .. }) => {
            Some(episode_caption(e.aired, None).into())
        }
        None => Some("Not in library".into()),
    }
}

/// Title of episode `n`: AniZip's, else the one in the name of the file that plays.
fn np_title(p: &Playing, show: &Show, n: u32) -> Option<SharedString> {
    if let Some(title) = show.meta(n).and_then(|m| m.best_title()) {
        return Some(title.to_owned().into());
    }
    if !p.is_current(n) {
        return None;
    }
    let named = seiton_matching::ParsedData::parse(&p.name).episode_title;
    match named.is_empty() {
        false => Some(named.into()),
        true => (n == 0).then(|| p.name.clone().into()),
    }
}

/// The box of the heading: large enough letters to stand above everything, on two lines of the
/// same length before they get smaller.
fn np_name(name: &str, stage: &Stage, window: &Window) -> gpui::Stateful<Div> {
    let (large, small) = if stage.wide {
        (layout::TEXT_DISPLAY, layout::TEXT_PAGE_TITLE)
    } else {
        (layout::TEXT_PAGE_TITLE, layout::TEXT_SECTION)
    };
    let room = stage.w - 2.0 * layout::SPACE_2XL;
    let mut font = window.text_style().font();
    font.weight = FontWeight::SEMIBOLD;
    let width = |size: f32| {
        let (font, size) = (font.clone(), ui_size(size).to_pixels(window.rem_size()));
        move |text: &str| {
            let run = TextRun {
                len: text.len(),
                font: font.clone(),
                ..Default::default()
            };
            let text = SharedString::from(text.replace('\n', " "));
            let line = window.text_system().shape_line(text, size, &[run], None);
            // gpui wraps by the width of each character, without kerning: a little more.
            f32::from(line.width) * 1.03
        }
    };
    let fits = [large, small].into_iter().find_map(|size| {
        let width = width(size);
        let all = width(name);
        let w = if all <= room {
            all
        } else {
            two_lines(name, width)
        };
        (w <= room).then_some((size, w))
    });
    let (size, w) = fits.unwrap_or((small, room));
    div()
        .id("np-page-title")
        .max_w(px(w.ceil()))
        .text_size(ui_size(size))
        .line_height(ui_size(size * 1.2))
        .font_weight(FontWeight::SEMIBOLD)
        .text_center()
        .line_clamp(2)
        .text_ellipsis()
}

/// The name, and the line about card `n` in the middle.
fn np_head(
    theme: &Theme,
    name: gpui::Stateful<Div>,
    n: u32,
    lead: Option<String>,
    title: Option<SharedString>,
    cx: &App,
) -> AnyElement {
    let line = div()
        .w_full()
        .max_w(px(COLUMN_W))
        .h(ui_size(layout::SPACE_XL))
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(layout::SPACE_SM_MD))
        .text_size(ui_size(layout::TEXT_SECTION))
        .children(lead.map(|lead| {
            div()
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .child(lead)
        }))
        .children(title.map(|title| {
            div()
                .min_w_0()
                .truncate()
                .text_color(title_color(theme))
                .child(cut_text(title))
        }));
    let line = if cx.reduce_motion() {
        line.into_any_element()
    } else {
        fade_quick(("np-line", n as usize), line).into_any_element()
    };
    div()
        .w_full()
        .px(px(layout::SPACE_2XL))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(layout::SPACE_SM))
        .child(name)
        .child(line)
        .into_any_element()
}

/// Muted, but readable on the picture behind the page.
fn title_color(theme: &Theme) -> Hsla {
    mix(theme.text_muted, theme.text, 0.5)
}

fn at(p: Point<Pixels>) -> (f32, f32) {
    (f32::from(p.x), f32::from(p.y))
}
