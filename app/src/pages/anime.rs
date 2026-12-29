//! Anime page (issue #2, MEDIA-09/10/11; layout #58): a banner hero with the title, actions and
//! the list panel, then the synopsis and episode list beside the details, related anime and
//! recognition settings. A page of the main window with back/forward history.
//! Opening refreshes the anime from AniList when online (at most every few minutes; F5
//! always does); offline the cached data is shown.
//!
//! The page is its own view (#301, like Torrents in #126): hover, scrolling and episode image
//! loads redraw only this page, and it asks the [`Shell`] for app-wide things (the anime
//! context menu, other pages, the Find torrents drawer) through [`AnimePageEvent`]s.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnimationExt as _, AnyElement, App, Bounds, Context, Div, ElementId, Entity, EventEmitter,
    Focusable as _, InteractiveElement as _, IntoElement as _, MouseButton, MouseDownEvent,
    ObjectFit, ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, canvas, div, img,
    linear_color_stop, linear_gradient, prelude::FluentBuilder as _, px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_core::format::{
    airing_status_name, format_date_range, format_duration_minutes, format_name, format_number,
    format_relative_time, format_season,
};
use seiton_core::{Anime, AnimeId, AnimeUserSettings, ListGroup, ListStatus, RelationType, Titles};
use seiton_mapping::AnimeMapping;
use seiton_store::QueueItem;
use seiton_ui::anime::status_dot;
use seiton_ui::button::{btn_ghost, btn_ghost_danger, btn_primary, icon_button};
use seiton_ui::cut_text::cut_text;
use seiton_ui::frost::faded_out;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::text_input;
use seiton_ui::menu::{float, menu_list, popover_card, score_trigger, select_row, select_trigger};
use seiton_ui::poster::poster;
use seiton_ui::score::{score_field, score_text};
use seiton_ui::theme::{Theme, ink, layout, wash, wash_level};
use seiton_ui::typography::ui_size;

use super::slider::{Slot, drag_tracker, fraction};
use super::{section_title, text_field};
use crate::date_picker::{DatePickers, date_field};
use crate::nav::Page;
use crate::shell::{ContextMenu, Shell};
use crate::state::{AppState, OrLog};

/// Synonyms the details list spells out; AniList can hold dozens in a dozen scripts.
const SYNONYMS_SHOWN: usize = 3;
/// Opening an anime again within this long does not refetch it (F5 still does).
const REFRESH_AFTER: Duration = Duration::from_secs(5 * 60);
/// Anime remembered from search results, relations and refreshes before the oldest go.
const MAX_HINTS: usize = 200;
const POSTER_W: f32 = crate::posters::MAX_POSTER_W;
const BANNER_H: f32 = 250.0;
/// How far the poster reaches up into the banner: almost to its top, so the title block lies
/// over the banner and the episodes start higher.
const POSTER_OVERLAP: f32 = BANNER_H - 24.0;
/// Width of the list panel and the most the side column grows.
const PANEL_W: f32 = 300.0;
/// Page width from which the list panel heads the side column: unfolding it then pushes the
/// details down instead of the synopsis. Narrower pages stack it under the title.
const SIDE_COLUMN_MIN_W: f32 = 64.0 + 480.0 + COLUMN_GAP + PANEL_W;
/// Between the main column and the side column.
const COLUMN_GAP: f32 = 48.0;
/// Related entries shown before "Show all": long shows have dozens (One Piece 61), and every
/// row is laid out on every scrolled frame.
const RELATIONS_SHOWN: usize = 8;
/// Synopses longer than this start collapsed to [`SYNOPSIS_LINES`] lines.
const SYNOPSIS_COLLAPSE_CHARS: usize = 240;
const SYNOPSIS_LINES: usize = 3;
/// Keeps synopsis lines readable on wide windows.
const SYNOPSIS_MAX_W: f32 = 680.0;
/// Notes save this long after the last keystroke, or right away when the field loses focus.
const NOTES_SAVE_DELAY: Duration = Duration::from_millis(800);

/// Editable recognition settings and notes (MEDIA-11).
struct AnimeForm {
    display_title: Entity<InputState>,
    synonyms: Entity<InputState>,
    folder: Entity<InputState>,
    notes: Entity<InputState>,
}

/// Whether a field takes the saved value. What the user types stays, but only on the page of the
/// anime it is for: the caret can stay in a field while another anime opens (Alt+Left).
fn refills(other: bool, typed: bool, focused: bool) -> bool {
    other || !(typed || focused)
}

/// Which Title & files fields have text that is not saved yet.
#[derive(Clone, Copy, Debug, Default)]
struct TypedFields {
    title: bool,
    synonyms: bool,
    folder: bool,
}

impl TypedFields {
    /// `saved` with the typed fields of `form`.
    fn over(self, saved: &AnimeUserSettings, form: AnimeUserSettings) -> AnimeUserSettings {
        let mut s = saved.clone();
        if self.title {
            s.display_title = form.display_title;
        }
        if self.synonyms {
            s.synonyms = form.synonyms;
        }
        if self.folder {
            s.folder = form.folder;
        }
        s
    }
}

/// What the anime page asks of the [`Shell`] (#301). Emitted rather than called, so the page
/// never updates the Shell while the Shell is updating it.
#[derive(Clone, Debug)]
pub enum AnimePageEvent {
    /// Open another anime's page (Related).
    OpenDetails(AnimeId),
    /// Open the anime context menu (More, a right click on a related anime).
    OpenMenu(ContextMenu),
    /// Open the Find torrents drawer for the anime.
    FindTorrents(AnimeId),
    /// Open the releases of an episode below its button.
    Releases(super::releases::EpisodeRef, Bounds<Pixels>),
    /// Open Search filtered to a genre.
    SearchGenre(String),
    /// Open Search filtered to a tag.
    SearchTag(String),
    /// Ask to move an episode file to Trash / Recycle Bin.
    DeleteFile(std::path::PathBuf),
}

/// The anime page as its own view (#301). One entity serves every anime: opening another
/// (a related anime, Back and Forward between two anime pages) points it at the new id and
/// resets what belongs to one anime, while the hints, refresh times and AniList links stay.
pub struct AnimePage {
    pub(super) state: Entity<AppState>,
    /// The Shell's page scroll, shared so its Back/Forward scroll restore (UX.md N3) covers
    /// this page as before.
    pub(super) scroll: ScrollHandle,
    /// Which select of the list panel is open (status, score), if any.
    select_open: Option<&'static str>,
    /// The list panel's Started and Completed pickers.
    dates: DatePickers,
    /// Anime the page shows; opening another refills the form.
    pub(super) shown: Option<AnimeId>,
    form: AnimeForm,
    /// Anime that are neither on the list nor in the cache (search results, relations), and
    /// what the last refresh returned.
    hints: HashMap<AnimeId, Anime>,
    /// AniList's own links (streaming sites, official site) per anime, from a refresh.
    links: HashMap<AnimeId, Vec<seiton_anilist::ExternalLink>>,
    refreshed: HashMap<AnimeId, Instant>,
    refreshing: Option<AnimeId>,
    /// Episode titles and air dates of the shown anime (AniZip), when known.
    pub(super) mapping: Option<(AnimeId, Arc<AnimeMapping>)>,
    /// Episode page; `None` shows the one with the next episode to watch.
    pub(super) episode_page: Option<usize>,
    /// Spring glide between episode pages (MOTION.md 4.10).
    pub(super) episode_glide: super::anime_episodes::PageGlide,
    /// Episode cube last shaken because it has no file: episode, animation key.
    pub(super) episode_shake: Option<(u32, usize)>,
    /// Episode card whose context menu is open, and where (#108).
    pub(super) episode_menu: Option<(u32, gpui::Point<gpui::Pixels>)>,
    /// Card flashed after "Go to episode": episode, animation key (#144).
    pub(super) episode_flash: Option<(u32, usize)>,
    /// "Go to episode" field of long shows.
    pub(super) episode_goto: Entity<InputState>,
    /// The episode the field's placeholder suggests.
    pub(super) episode_goto_hint: std::cell::Cell<u32>,
    /// Width of the episode grid, measured while painting; columns follow it.
    pub(super) episode_grid_w: std::rc::Rc<std::cell::Cell<f32>>,
    /// Where the episode grid starts in the page's scrolled content, from the last paint:
    /// Go to episode glides there (MOTION.md 4.10).
    pub(super) episode_grid_y: std::rc::Rc<std::cell::Cell<f32>>,
    /// Screen bounds of the rendered Releases buttons on the episode cards (cleared each render), so
    /// `ReleaseNotFound` opens the small Releases popup below that button when on screen.
    pub(super) episode_anchors: std::rc::Rc<
        std::cell::RefCell<HashMap<u32, (super::releases::EpisodeRef, super::releases::Place)>>,
    >,
    /// Width of the page, measured the same way; picks the layout.
    page_w: std::rc::Rc<std::cell::Cell<f32>>,
    /// Where the list panel's progress slider was laid out.
    progress_slot: Slot,
    /// The progress slider being dragged: the anime and the episode under the pointer.
    progress_drag: Option<(AnimeId, u32)>,
    /// Long synopsis shown in full.
    synopsis_open: bool,
    /// List panel showing dates, rewatches and notes.
    entry_open: bool,
    /// Recognition settings unfolded.
    recognition_open: bool,
    /// Every related entry shown, not just the first [`RELATIONS_SHOWN`].
    relations_open: bool,
    /// Anime whose notes were typed in but not saved yet.
    notes_dirty: Option<AnimeId>,
    /// Bumped on every notes keystroke; only the last pending save runs.
    notes_generation: u64,
    /// Anime whose Title & files fields were typed in but not saved yet, and which ones.
    recognition_dirty: Option<(AnimeId, TypedFields)>,
    /// Bumped on every Title & files keystroke; only the last pending save runs.
    recognition_generation: u64,
    /// `AppState::list_version` the form was filled from.
    form_version: u64,
}

impl EventEmitter<AnimePageEvent> for AnimePage {}

impl AnimePage {
    pub fn new(
        state: Entity<AppState>,
        scroll: ScrollHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The list entry, library, queue, stills and resume positions live in `AppState`.
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        // Stills and thumbnails tell only this page (#301).
        cx.subscribe(
            &state,
            |_, _, _: &crate::stills::EpisodeImagesChanged, cx| cx.notify(),
        )
        .detach();
        Self {
            state,
            scroll,
            select_open: None,
            dates: Default::default(),
            shown: None,
            form: AnimeForm {
                display_title: {
                    let field = text_field(window, cx, "Default");
                    cx.subscribe_in(&field, window, |this, _, ev: &InputEvent, _, cx| match ev {
                        InputEvent::Change => this.recognition_changed(|t| t.title = true, cx),
                        InputEvent::Blur | InputEvent::PressEnter { .. } => {
                            this.flush_recognition(cx)
                        }
                        _ => {}
                    })
                    .detach();
                    field
                },
                synonyms: {
                    let field = text_field(window, cx, "Separate with ;");
                    cx.subscribe_in(&field, window, |this, _, ev: &InputEvent, _, cx| match ev {
                        InputEvent::Change => this.recognition_changed(|t| t.synonyms = true, cx),
                        InputEvent::Blur | InputEvent::PressEnter { .. } => {
                            this.flush_recognition(cx)
                        }
                        _ => {}
                    })
                    .detach();
                    field
                },
                folder: {
                    let field = text_field(window, cx, "Folder path");
                    cx.subscribe_in(&field, window, |this, _, ev: &InputEvent, _, cx| match ev {
                        InputEvent::Change => this.recognition_changed(|t| t.folder = true, cx),
                        InputEvent::Blur | InputEvent::PressEnter { .. } => {
                            this.flush_recognition(cx)
                        }
                        _ => {}
                    })
                    .detach();
                    field
                },
                notes: {
                    let field = text_field(window, cx, "");
                    cx.subscribe_in(&field, window, |this, _, ev: &InputEvent, _, cx| match ev {
                        InputEvent::Change => this.notes_changed(cx),
                        InputEvent::Blur => this.flush_notes(cx),
                        _ => {}
                    })
                    .detach();
                    field
                },
            },
            hints: HashMap::new(),
            links: HashMap::new(),
            refreshed: HashMap::new(),
            refreshing: None,
            mapping: None,
            episode_page: None,
            episode_glide: super::anime_episodes::PageGlide::new(),
            episode_shake: None,
            episode_menu: None,
            episode_flash: None,
            episode_goto: {
                let field = text_field(window, cx, "");
                cx.subscribe_in(&field, window, |this, _, ev: &InputEvent, _, cx| {
                    if let InputEvent::PressEnter { .. } = ev {
                        this.go_to_episode(cx);
                    }
                })
                .detach();
                field
            },
            episode_goto_hint: std::cell::Cell::new(0),
            episode_grid_w: std::rc::Rc::new(std::cell::Cell::new(0.0)),
            episode_grid_y: std::rc::Rc::new(std::cell::Cell::new(0.0)),
            episode_anchors: std::rc::Rc::default(),
            page_w: std::rc::Rc::new(std::cell::Cell::new(0.0)),
            progress_slot: Default::default(),
            progress_drag: None,
            synopsis_open: false,
            entry_open: false,
            recognition_open: false,
            relations_open: false,
            notes_dirty: None,
            notes_generation: 0,
            recognition_dirty: None,
            recognition_generation: 0,
            form_version: 0,
        }
    }

    /// Remember `anime` for when it is neither on the list nor cached.
    pub fn hint(&mut self, anime: Anime) {
        if self.hints.len() >= MAX_HINTS {
            self.hints.clear();
        }
        self.hints.insert(anime.id, anime);
    }

    pub fn anime(&self, id: AnimeId) -> Option<Anime> {
        self.hints.get(&id).cloned()
    }

    pub(super) fn mapping_for(&self, id: AnimeId) -> Option<&AnimeMapping> {
        self.mapping
            .as_ref()
            .filter(|(m, _)| *m == id)
            .map(|(_, m)| m.as_ref())
    }

    /// Whether an anime-page menu, select or date picker is open.
    pub(super) fn has_open_overlay(&self) -> bool {
        self.episode_menu.is_some() || self.select_open.is_some() || self.dates.is_open()
    }

    /// Esc (#14): the episode menu, an open select of the list panel or its date picker.
    /// True when something closed.
    pub(crate) fn close_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = self.episode_menu.take().is_some()
            || self.select_open.take().is_some()
            || self.dates.close();
        if closed {
            cx.notify();
        }
        closed
    }

    /// Leaving the page: drop the menus that [`Self::close_on_escape`] closes, so Esc on the
    /// next page does not act on one that is no longer drawn.
    pub(crate) fn close_overlays(&mut self, cx: &mut Context<Self>) {
        self.episode_menu = None;
        self.select_open = None;
        self.dates.close();
        cx.notify();
    }

    /// Outside-press handler for the list panel's selects: closes whichever is open.
    fn dismiss_select(
        cx: &mut Context<Self>,
    ) -> impl Fn(&gpui::MouseDownEvent, &mut Window, &mut App) + 'static {
        cx.listener(|this, _, _, cx| {
            this.select_open = None;
            cx.notify();
        })
    }

    /// The poster for `anime`, requested after this frame when it is not known yet.
    fn poster_of(&self, anime: &Anime, cx: &mut App) -> Option<gpui::ImageSource> {
        crate::posters::poster_for(&self.state, anime, cx)
    }

    /// The anime: list row first (freshest), then what the page has seen.
    fn page_anime(&self, id: AnimeId, cx: &App) -> Option<Anime> {
        self.state
            .read(cx)
            .row(id)
            .map(|r| r.anime.clone())
            .or_else(|| self.anime(id))
    }

    /// The page was shown for `id`: a new anime resets the page, then the anime is
    /// refreshed when stale and its episode mapping loaded.
    pub(crate) fn opened(&mut self, id: AnimeId, window: &mut Window, cx: &mut Context<Self>) {
        let other = self.shown != Some(id);
        if other {
            self.flush_notes(cx);
            self.flush_recognition(cx);
            self.shown = Some(id);
            self.episode_page = None;
            self.episode_glide.reset();
            self.episode_shake = None;
            self.episode_menu = None;
            self.episode_flash = None;
            self.synopsis_open = false;
            self.entry_open = false;
            self.recognition_open = false;
            self.relations_open = false;
        }
        self.fill_anime_form(id, other, window, cx);
        if self.page_anime(id, cx).is_none() {
            let cached = self
                .state
                .read(cx)
                .services
                .store
                .get_anime(id)
                .or_log("the anime");
            if let Some(a) = cached {
                self.hint(a);
            }
        }
        let fresh = self
            .refreshed
            .get(&id)
            .is_some_and(|t| t.elapsed() < REFRESH_AFTER);
        if !fresh {
            self.refresh(id, cx);
        }
        self.load_mapping(id, cx);
        cx.notify();
    }

    /// Show the saved values, except in a field that is being typed in. `other`: another anime
    /// was shown before, so every field still has that one's text.
    fn fill_anime_form(
        &mut self,
        id: AnimeId,
        other: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typed = self.recognition_dirty.map(|(_, t)| t).unwrap_or_default();
        let notes_typed = self.notes_dirty.is_some();
        self.form_version = self.state.read(cx).list_version();
        let (user, notes, folder_placeholder): (AnimeUserSettings, String, String) = {
            let s = self.state.read(cx);
            let placeholder = s
                .library()
                .and_then(|l| l.known_folder(id))
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Folder path".into());
            (
                s.user.get(&id).cloned().unwrap_or_default(),
                s.row(id).map(|r| r.entry.notes.clone()).unwrap_or_default(),
                placeholder,
            )
        };
        let f = &self.form;
        f.folder.update(cx, |i, cx| {
            i.set_placeholder(folder_placeholder, window, cx)
        });
        let set = |e: &Entity<InputState>,
                   typed: bool,
                   v: String,
                   window: &mut Window,
                   cx: &mut Context<Self>| {
            let focused = e.focus_handle(cx).is_focused(window);
            if refills(other, typed, focused) && e.read(cx).value() != v {
                e.update(cx, |i, cx| i.set_value(v, window, cx))
            }
        };
        set(
            &f.display_title,
            typed.title,
            user.display_title,
            window,
            cx,
        );
        set(
            &f.synonyms,
            typed.synonyms,
            user.synonyms.join("; "),
            window,
            cx,
        );
        set(&f.folder, typed.folder, user.folder, window, cx);
        set(&f.notes, notes_typed, notes, window, cx);
    }

    /// Refetch the anime from AniList (page open, F5); offline the
    /// cache stays. Away from the anime's page the result comes as a toast (MEDIA-01).
    pub(crate) fn refresh(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        let sync = self.state.read(cx).services.sync.clone();
        self.refreshing = Some(id);
        let task = gpui_tokio::Tokio::spawn(cx, async move { sync.refresh_anime(id).await });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |page, cx| {
                if page.refreshing == Some(id) {
                    page.refreshing = None;
                }
                let elsewhere = page.state.read(cx).page() != Page::Anime(id);
                match result {
                    Ok(Ok(d)) => {
                        page.refreshed.insert(id, Instant::now());
                        page.links.insert(id, d.external_links);
                        page.state.update(cx, |s, cx| {
                            s.request_posters(std::iter::once(&d.anime), cx);
                            if elsewhere {
                                let title = s.display_title(id);
                                s.flash(format!("Refreshed {title}"), false);
                            }
                        });
                        page.hint(d.anime);
                    }
                    Ok(Err(e)) if elsewhere => page.state.update(cx, |s, _| {
                        let title = s.display_title(id);
                        s.flash(format!("Could not refresh {title}: {e}"), true);
                    }),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Episode titles and air dates (AniZip): from the cache, fetched when stale and online.
    /// Asked on every open, so a mapping kept from earlier in the session catches up once the
    /// cache refreshes (#177); the shown one stays until the answer arrives.
    fn load_mapping(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        let sync = self.state.read(cx).services.sync.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move { sync.mapping(id).await });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(m))) = task.await {
                let _ = this.update(cx, |this, cx| {
                    if this.shown == Some(id) {
                        this.mapping = Some((id, Arc::new(m)));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// MEDIA-11: Title & files fields save once typing pauses, or right away on blur/Enter.
    fn recognition_changed(&mut self, typed: fn(&mut TypedFields), cx: &mut Context<Self>) {
        let Some(id) = self.shown else { return };
        typed(
            &mut self
                .recognition_dirty
                .get_or_insert((id, TypedFields::default()))
                .1,
        );
        self.recognition_generation += 1;
        let generation = self.recognition_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTES_SAVE_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                if this.recognition_generation == generation {
                    this.flush_recognition(cx);
                }
            });
        })
        .detach();
    }

    /// Save what was typed of display title, recognition synonyms and folder since the last
    /// save. The other fields may have changed elsewhere: they stay.
    pub(crate) fn flush_recognition(&mut self, cx: &mut App) {
        let Some((id, typed)) = self.recognition_dirty.take() else {
            return;
        };
        let f = &self.form;
        let display_title = f.display_title.read(cx).value().trim().to_string();
        let synonyms: Vec<String> = f
            .synonyms
            .read(cx)
            .value()
            .split([';', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let folder = f.folder.read(cx).value().trim().to_string();
        let form = AnimeUserSettings {
            display_title,
            synonyms,
            folder,
        };
        self.state.update(cx, |s, cx| {
            let current = s.user.get(&id).cloned().unwrap_or_default();
            let settings = typed.over(&current, form);
            if current == settings {
                return;
            }
            match s.services.store.set_anime_user(id, &settings) {
                Ok(()) => s.reload_rows(&[id]),
                Err(e) => s.flash(format!("Could not save: {e}"), true),
            }
            cx.notify();
        });
    }

    /// MEDIA-10: notes save by themselves once typing pauses, so a sentence is one edit
    /// in the sync queue instead of one per keystroke.
    fn notes_changed(&mut self, cx: &mut Context<Self>) {
        self.notes_dirty = self.shown;
        self.notes_generation += 1;
        let generation = self.notes_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTES_SAVE_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                if this.notes_generation == generation {
                    this.flush_notes(cx);
                }
            });
        })
        .detach();
    }

    /// Save notes typed since the last save (pause, focus lost, another anime opened, the
    /// window closing).
    pub(crate) fn flush_notes(&mut self, cx: &mut App) {
        let Some(id) = self.notes_dirty.take() else {
            return;
        };
        let notes = self.form.notes.read(cx).value().to_string();
        self.state.update(cx, |s, cx| {
            if s.row(id).is_some_and(|r| r.entry.notes != notes) {
                s.edit_entry(id, |e| e.notes = notes, cx);
            }
        });
    }

    /// Banner image: AniList's banner, else the blurred cover; requested after this frame.
    fn banner_of(&self, anime: &Anime, cx: &mut Context<Self>) -> Option<gpui::ImageSource> {
        let (url, blur) = match (&anime.banner_url, &anime.cover_url) {
            (Some(b), _) => (b.clone(), false),
            (None, Some(c)) => (c.clone(), true),
            (None, None) => return None,
        };
        if let Some(source) = self.state.read(cx).banner.get(&url, blur) {
            return Some(source);
        }
        let state = self.state.clone();
        cx.defer(move |cx| state.update(cx, |s, cx| s.request_banner(&url, blur, cx)));
        None
    }

    /// The page: banner hero with the title, actions and list panel, then the synopsis and
    /// episodes beside the details, related anime and recognition settings.
    fn anime_page(
        &mut self,
        id: AnimeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let Some(anime) = self.page_anime(id, cx) else {
            return self.anime_missing(&theme, id).into_any_element();
        };
        let (banner, title, panel) = self.anime_hero(&theme, &anime, window, cx);
        let measured = self.page_w.get();
        let stack = div()
            .flex()
            .flex_col()
            .gap(px(36.0))
            .children(self.anime_synopsis(&theme, &anime, cx))
            .child(self.anime_episodes(&theme, &anime, window, cx));
        let details = div()
            .flex()
            .flex_col()
            .gap(px(36.0))
            .child(card(&theme).child(self.anime_details(&theme, &anime, cx)))
            .children(anime_tags(&theme, &anime, cx).map(|tags| card(&theme).child(tags)))
            .children(
                self.anime_relations(&theme, &anime, cx)
                    .map(|rel| card(&theme).child(rel)),
            )
            .child(self.anime_recognition(&theme, id, cx));
        let content = if measured <= 0.0 || measured >= SIDE_COLUMN_MIN_W {
            wide_layout(measured, title, stack, panel, details)
        } else {
            narrow_layout(title, stack, panel, details)
        };
        // Measure the page while painting; crossing the breakpoint draws the page again.
        let body = div()
            .relative()
            .flex()
            .flex_col()
            .pb(px(24.0))
            .child(banner)
            .child(content)
            .child(measure_width(self.page_w.clone(), cx));
        seiton_ui::scroll::scroll_column("anime-scroll", &self.scroll, body).into_any_element()
    }

    /// The anime is neither on the list nor cached: loading, or offline.
    fn anime_missing(&self, theme: &Theme, id: AnimeId) -> Div {
        let body = if self.refreshing == Some(id) {
            super::loading_row(theme, "anime-loading", "Loading\u{2026}")
        } else {
            super::empty_state(
                theme,
                Icon::Offline,
                "Not available offline",
                "Go online and press F5 to load.",
            )
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(body)
    }

    /// The banner, the poster with the title block and its actions, and the list panel; the
    /// page places the last two over the banner's foot.
    fn anime_hero(
        &mut self,
        theme: &Theme,
        anime: &Anime,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Div, Div) {
        let id = anime.id;
        let banner = self.hero_banner(theme, anime, cx);
        let source = self.poster_of(anime, cx);
        let state = self.state.read(cx);
        let title = state.title_of(anime);
        let next = state
            .row(id)
            .map(|r| {
                let next =
                    seiton_library::next_episode_number(Some(&r.entry), anime.total_episodes());
                (next, next > r.entry.progress)
            })
            // One that is not here is not offered again after the last episode.
            .filter(|(n, new)| {
                state.available_episodes(id).contains(n) || (*new && state.can_stream(id, *n))
            })
            .map(|(n, _)| n);
        let mut alt: Vec<String> = alt_titles(&anime.titles, &title);
        alt.dedup();
        let eyebrow = eyebrow(anime);
        let actions = self.hero_actions(theme, id, next, cx);

        // Over the banner, secondary lines use the full text colour: the scrim guarantees
        // contrast for that one, not for muted text (R1).
        let secondary = theme.text;
        let ident = div()
            .flex_grow(1.0)
            .flex_basis(px(320.0))
            .min_w_0()
            .pb(px(4.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .when(!eyebrow.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(secondary)
                        .child(eyebrow),
                )
            })
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_PAGE_TITLE + 6.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .line_height(ui_size(32.0))
                    .child(title),
            )
            .when(!alt.is_empty(), |el| {
                el.child(
                    div()
                        .mt(px(-4.0))
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(secondary)
                        .truncate()
                        .child(cut_text(alt.join("  /  "))),
                )
            })
            .when(!anime.genres.is_empty(), |el| {
                el.child(chips(
                    theme,
                    "anime-genre",
                    anime.genres.iter().cloned(),
                    false,
                    cx,
                ))
            })
            .child(div().pt(px(4.0)).child(actions));

        let panel = self.anime_entry(theme, anime, window, cx);
        // Poster and title sit on the banner's bottom edge.
        let poster_el = div()
            .id("anime-poster")
            .flex_none()
            .cursor_pointer()
            .rounded(px(layout::PANEL_RADIUS))
            .shadow_lg()
            .child(poster(
                theme,
                ("anime-poster-img", id.0 as usize),
                source,
                POSTER_W,
            ))
            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&id.anilist_url())));
        let title = div()
            .min_w_0()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_end()
            .gap(px(32.0))
            .child(poster_el)
            .child(ident);
        (banner, title, panel)
    }

    /// The banner with its parallax, scrim and fade into the page.
    fn hero_banner(&self, theme: &Theme, anime: &Anime, cx: &mut Context<Self>) -> AnyElement {
        let banner = self.banner_of(anime, cx);
        // Parallax (MOTION.md 4.10): the banner scrolls at 0.6x and dims as the page scrolls
        // past it, gone by the time it leaves. Scrolling re-renders the page anyway; off with
        // reduced motion.
        let scrolled = (-f32::from(self.scroll.offset().y)).clamp(0.0, BANNER_H);
        let (parallax, dim) = if cx.reduce_motion() {
            (0.0, 0.0)
        } else {
            (scrolled * 0.4, scrolled / BANNER_H)
        };
        let banner_el = div()
            .relative()
            .w_full()
            .h(px(BANNER_H))
            .overflow_hidden()
            .bg(ink(0.04))
            .when_some(banner, |el, source| {
                el.child(
                    img(source)
                        .absolute()
                        .left_0()
                        .top(px(parallax))
                        .w_full()
                        .h(px(BANNER_H))
                        .object_fit(ObjectFit::Cover)
                        .opacity(if anime.banner_url.is_some() { 1.0 } else { 0.6 } * (1.0 - dim)),
                )
            })
            // The scrim under the title block keeps its text at 4.5:1 on any banner (R1),
            // then the banner fades into the page over its whole height without a hard edge.
            // `faded_out` takes the bottom edge to transparent, so a translucent page (#137)
            // or the background glow (UI-27) shows through instead of an opaque band.
            .child(div().absolute().size_full().bg(theme.banner_scrim()))
            // The fade reaches 1px past the bottom: the parallax-shifted image overhangs the
            // banner, and at a fractional scroll offset the fade's anti-aliased bottom edge
            // let a hairline of it through. Both are now cut by the same clip.
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(px(BANNER_H + 1.0))
                    .bg(linear_gradient(
                        180.0,
                        linear_color_stop(theme.bg.opacity(0.0), 0.0),
                        linear_color_stop(theme.bg, 1.0),
                    )),
            );
        faded_out(banner_el).into_any_element()
    }

    /// Play and Find torrents; everything else (trailer, folder, AniList, search and external
    /// links, removal) lives in More, the same menu as a right click on the anime anywhere
    /// else (MEDIA-01).
    fn hero_actions(
        &self,
        theme: &Theme,
        id: AnimeId,
        next: Option<u32>,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut actions = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0));
        // Not on the list, the list panel offers the add buttons instead.
        if let Some(n) = next {
            actions = actions.child(
                btn_primary(theme, self.state.read(cx).play_label(id, n))
                    .id("anime-play-next")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |s, cx| s.play_next(id, cx));
                    })),
            );
        }
        actions
            .child(
                action_button(theme, Icon::Magnet, "Find torrents")
                    .id("anime-torrents")
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(AnimePageEvent::FindTorrents(id));
                    })),
            )
            .child(
                action_button(theme, Icon::More, "More")
                    .id("anime-more")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                            cx.emit(AnimePageEvent::OpenMenu(ContextMenu {
                                anime: id,
                                episode: None,
                                position: ev.position,
                            }));
                            cx.stop_propagation();
                        }),
                    ),
            )
    }

    /// MEDIA-10: the list panel. Status, score and progress up front; dates, rewatches, notes
    /// and removal folded away. Not on the list: the two add buttons.
    fn anime_entry(
        &mut self,
        theme: &Theme,
        anime: &Anime,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = anime.id;
        let panel = entry_panel(theme);
        let state = self.state.read(cx);
        let Some(row) = state.row(id).cloned() else {
            return self.entry_add(theme, panel, anime, cx);
        };
        let queued = state.queue_item(id).cloned();
        let now = AppState::now();
        let (chip, problem) = self.sync_state(theme, id, queued.as_ref(), now, cx);
        let status_select = self.entry_status_select(theme, id, row.entry.status.group(), cx);
        let score_select = self.entry_score_select(theme, id, row.entry.score, cx);
        let progress = entry_progress(
            theme,
            id,
            row.entry.progress,
            anime.total_episodes(),
            self.progress_drag.filter(|d| d.0 == id).map(|d| d.1),
            &self.progress_slot,
            cx,
        );
        let more_toggle = self.entry_more_toggle(theme, cx);
        let details = self
            .entry_open
            .then(|| self.entry_details(theme, id, &row, cx));
        panel
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(section_title(theme, "My list"))
                    .child(chip),
            )
            .children(problem)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(status_select)
                    .child(score_select),
            )
            .child(progress)
            .child(more_toggle)
            .children(details)
    }

    /// The list panel of an anime not on the list: the two add buttons.
    fn entry_add(&self, theme: &Theme, panel: Div, anime: &Anime, cx: &mut Context<Self>) -> Div {
        // Only the common two; the status can be changed right after adding.
        let add = |group: ListGroup, primary: bool, cx: &mut Context<Self>| {
            let anime = anime.clone();
            let label = group.name().to_string();
            let button = if primary {
                btn_primary(theme, label)
            } else {
                btn_ghost(theme, label)
            };
            button
                .id(ElementId::from(SharedString::from(format!(
                    "anime-add-{}",
                    group.name()
                ))))
                .flex_1()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state
                        .update(cx, |s, cx| s.add_to_list(&anime, group.status(), cx));
                }))
        };
        panel.child(section_title(theme, "Add to list")).child(
            div()
                .flex()
                .flex_row()
                .gap(px(6.0))
                .child(add(ListGroup::Watching, true, cx))
                .child(add(ListGroup::Planning, false, cx)),
        )
    }

    /// Click handler that opens the select `key`, or closes it when open.
    fn toggle_select(
        key: &'static str,
    ) -> impl Fn(&mut Self, &gpui::ClickEvent, &mut Window, &mut Context<Self>) + 'static {
        move |this, _, _, cx| {
            this.select_open = if this.select_open == Some(key) {
                None
            } else {
                Some(key)
            };
            cx.notify();
        }
    }

    /// The list status select of the list panel.
    fn entry_status_select(
        &self,
        theme: &Theme,
        id: AnimeId,
        group: ListGroup,
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.select_open == Some("anime-status");
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .child(
                select_trigger(theme, group.name(), open)
                    .id("anime-status")
                    .on_click(cx.listener(Self::toggle_select("anime-status"))),
            )
            .when(open, |el| {
                let menu = popover_card(theme)
                    .w(px(170.0))
                    .children(ListGroup::ALL.map(|g| {
                        select_row(theme, g.name(), g == group)
                            .id(ElementId::from(SharedString::from(format!(
                                "anime-status-{}",
                                g.name()
                            ))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_open = None;
                                this.state
                                    .update(cx, |s, cx| s.set_status(id, g.status(), cx));
                            }))
                    }));
                el.child(float(
                    "anime-status-menu",
                    menu,
                    layout::CONTROL_H + 4.0,
                    Self::dismiss_select(cx),
                ))
            })
    }

    /// The score select of the list panel, in the user's score format.
    fn entry_score_select(
        &self,
        theme: &Theme,
        id: AnimeId,
        current: u8,
        cx: &mut Context<Self>,
    ) -> Div {
        let fmt = self.state.read(cx).score_format();
        let open = self.select_open == Some("anime-score");
        div()
            .relative()
            .flex_none()
            // Wide enough for "No score" and the chevron.
            .w(px(118.0))
            .child(
                score_trigger(theme, fmt.format_or(current, "No score"), open)
                    .id("anime-score")
                    .on_click(cx.listener(Self::toggle_select("anime-score"))),
            )
            .when(open, |el| {
                let field = score_field(
                    ("anime-score-field", id.0 as usize),
                    fmt,
                    cx.listener(move |this, v: &u8, _, cx| {
                        this.select_open = None;
                        this.state.update(cx, |s, cx| s.set_score(id, *v, cx));
                        cx.notify();
                    }),
                );
                // At least the trigger's 118 px width so "No score" stays on one line (#348).
                // The field takes the width it gets, so with it the card needs one.
                let menu = popover_card(theme)
                    .min_w(px(118.0))
                    .when(field.is_some(), |el| el.w(px(118.0)))
                    .children(field)
                    .child(menu_list("anime-score-list").children(
                        fmt.choices(Some(current)).into_iter().map(|(v, l, on)| {
                            select_row(
                                theme,
                                score_text(theme, if v == 0 { "No score".to_string() } else { l }),
                                on,
                            )
                            .id(ElementId::from(SharedString::from(format!(
                                "anime-score-{v}"
                            ))))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.select_open = None;
                                    this.state.update(cx, |s, cx| s.set_score(id, v, cx));
                                },
                            ))
                        }),
                    ));
                el.child(float(
                    "anime-score-menu",
                    menu,
                    layout::CONTROL_H + 4.0,
                    Self::dismiss_select(cx),
                ))
            })
    }

    /// "Dates, rewatches and notes": folds the rest of the list panel in and out.
    fn entry_more_toggle(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let open = self.entry_open;
        let text = theme.text;
        div()
            .id("anime-entry-more")
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .pt(px(10.0))
            .border_t_1()
            .border_color(theme.border)
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_muted)
            .cursor_pointer()
            .hover(move |s| s.text_color(text))
            .child("More options")
            .child(
                icon(if open {
                    Icon::ChevronUp
                } else {
                    Icon::ChevronDown
                })
                .size(px(12.0))
                .text_color(theme.text_faint),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.entry_open = !this.entry_open;
                cx.notify();
            }))
    }
}

impl Render for AnimePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        self.state.update(cx, |s, cx| s.poll_transfers(cx));
        match self.shown {
            Some(id) => {
                // A sync or another page may have changed what the fields show.
                if self.form_version != self.state.read(cx).list_version() {
                    self.fill_anime_form(id, false, window, cx);
                }
                self.anime_page(id, window, cx)
            }
            None => div().into_any_element(),
        }
    }
}

impl Shell {
    /// Show the anime page for `id` (list rows, cards, search, schedule, now playing...).
    pub(crate) fn open_details(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        self.menu = None;
        let hint = self
            .collections
            .read(cx)
            .page_anime(id)
            .or_else(|| self.schedule.read(cx).anime(id));
        if let Some(a) = hint {
            self.anime.update(cx, |page, _| page.hint(a));
        }
        self.state
            .update(cx, |s, cx| s.navigate(Page::Anime(id), cx));
        cx.notify();
    }

    pub(super) fn anime_page_opened(
        &mut self,
        id: AnimeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.anime
            .update(cx, |page, cx| page.opened(id, window, cx));
    }

    /// Refetch the anime from AniList (F5 on its page).
    pub(super) fn refresh_anime(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        self.anime.update(cx, |page, cx| page.refresh(id, cx));
    }

    /// Requests from the anime page (#301).
    pub(crate) fn on_anime_page_event(
        &mut self,
        ev: &AnimePageEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            AnimePageEvent::OpenDetails(id) => self.open_details(*id, cx),
            AnimePageEvent::OpenMenu(menu) => self.open_menu(menu.clone(), cx),
            AnimePageEvent::FindTorrents(id) => self.open_find_torrents(*id, None, window, cx),
            AnimePageEvent::Releases(of, at) => self.open_releases(of.clone(), *at, window, cx),
            AnimePageEvent::SearchGenre(genre) => {
                self.browse_all(|q| q.genres.push(genre.clone()), cx)
            }
            AnimePageEvent::SearchTag(tag) => self.browse_all(|q| q.tags.push(tag.clone()), cx),
            AnimePageEvent::DeleteFile(path) => {
                let label = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| path.display().to_string());
                self.confirm = Some(crate::shell::Confirm::DeleteFile {
                    path: path.clone(),
                    label,
                });
                cx.notify();
            }
        }
    }
}

/// Wide pages: title, synopsis and episodes on the left; the list panel heads the side
/// column, both reaching up into the banner.
fn wide_layout(measured: f32, title: Div, stack: Div, panel: Div, details: Div) -> Div {
    let main = div().flex_grow(2.0).flex_basis(px(420.0)).min_w_0();
    // Once the page is measured the main column gets its width outright: flex would lay the
    // whole column out at trial widths first, several times a frame, and long shows made
    // that the cost of every scrolled frame.
    let main = if measured > 0.0 {
        main.flex_none().w(px(main_column_w(measured)))
    } else {
        main
    };
    let side = div()
        .flex_grow(1.0)
        .flex_basis(px(280.0))
        .max_w(px(PANEL_W))
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(36.0));
    div()
        .relative()
        .px(px(layout::PAGE_GUTTER))
        .mt(px(-POSTER_OVERLAP))
        .flex()
        .flex_row()
        .items_start()
        .gap(px(COLUMN_GAP))
        .child(
            main.flex()
                .flex_col()
                .gap(px(36.0))
                .child(title)
                .child(stack),
        )
        .child(side.flex_none().w(px(PANEL_W)).child(panel).child(details))
}

/// Narrow pages (W1): the list panel and the details take the full width instead of a fixed
/// column with an empty row beside it.
fn narrow_layout(title: Div, stack: Div, panel: Div, details: Div) -> Div {
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .relative()
                .px(px(layout::PAGE_GUTTER))
                .mt(px(-POSTER_OVERLAP))
                .flex()
                .flex_col()
                .gap(px(32.0))
                .child(title)
                .child(panel.w_full()),
        )
        .child(
            div()
                .px(px(layout::PAGE_GUTTER))
                .pt(px(36.0))
                .flex()
                .flex_col()
                .gap(px(36.0))
                .child(stack)
                .child(details),
        )
}

/// An empty layer over its parent that stores the parent's painted width in `cell`. A new
/// width draws the page again (after this frame: it is a cached view, and a window refresh
/// would redraw every cached view).
pub(super) fn measure_width<T: 'static>(
    cell: std::rc::Rc<std::cell::Cell<f32>>,
    cx: &Context<T>,
) -> gpui::Canvas<()> {
    let page = cx.entity().entity_id();
    canvas(
        move |bounds, _, cx| {
            let w = f32::from(bounds.size.width);
            if (w - cell.get()).abs() > 0.5 {
                cell.set(w);
                cx.defer(move |cx| cx.notify(page));
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// One quiet line above the title: format, season, episodes and score.
fn eyebrow(anime: &Anime) -> String {
    [
        format_name(anime.format).to_string(),
        format_season(&anime.season_info(), ""),
        anime
            .total_episodes()
            .map(|n| format!("{n} episode{}", if n == 1 { "" } else { "s" }))
            .unwrap_or_default(),
        seiton_core::score::format_average(anime.average_score, ""),
    ]
    .into_iter()
    .filter(|s| !s.is_empty() && s != "Unknown")
    .collect::<Vec<_>>()
    .join("  ·  ")
}

/// The list panel's card.
fn entry_panel(theme: &Theme) -> Div {
    div()
        .flex_none()
        .w(px(PANEL_W))
        .flex()
        .flex_col()
        .gap(px(16.0))
        .p(px(18.0))
        .rounded(px(layout::CARD_RADIUS))
        .border_1()
        .border_color(theme.border_strong)
        .bg(theme.surface_card)
}

/// A control of the list panel with its label above.
fn labelled(theme: &Theme, label: &'static str, control: AnyElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_faint)
                .child(label),
        )
        .child(control)
}

/// Rewatch, or Stop rewatching while the entry is being rewatched.
fn rewatch_button(
    theme: &Theme,
    id: AnimeId,
    entry: &seiton_core::ListEntry,
    cx: &mut Context<AnimePage>,
) -> gpui::Stateful<Div> {
    let rewatching = entry.status.is_rewatching();
    btn_ghost(
        theme,
        if rewatching {
            "Stop rewatching"
        } else {
            "Rewatch"
        },
    )
    .id("anime-rewatch")
    .on_click(cx.listener(move |this, _, _, cx| {
        this.state.update(cx, |s, cx| {
            let Some(mut e) = s.entry_before(id) else {
                return;
            };
            let title = s.display_title(id);
            let text = if rewatching {
                // Watched to the end once already: progress goes back to the total.
                s.apply_status(&mut e, ListStatus::Completed);
                format!("Stopped rewatching {title}")
            } else {
                // Rewatch resets progress (MEDIA-10).
                e.status = ListStatus::Repeating;
                e.progress = 0;
                format!("Rewatching {title}")
            };
            s.save_undoable(id, e, crate::state::UndoKind::Status, text, cx);
        })
    }))
}

/// The knob of the progress slider.
const KNOB: f32 = 12.0;

/// The episode at `at` (0..1) along a progress slider of `total` episodes.
fn episode_at(at: f32, total: u32) -> u32 {
    ((at * total as f32).round() as u32).min(total)
}

/// Watched of total with a slider and the minus and plus buttons. `drag` is the episode under
/// the pointer while the slider is dragged.
fn entry_progress(
    theme: &Theme,
    id: AnimeId,
    watched: u32,
    total: Option<u32>,
    drag: Option<u32>,
    slot: &Slot,
    cx: &mut Context<AnimePage>,
) -> Div {
    let watched = drag.unwrap_or(watched);
    let slides = total.is_some_and(|t| t > 0);
    let ratio = total
        .filter(|t| *t > 0)
        .map_or(0.0, |t| (watched as f32 / t as f32).min(1.0));
    let step = |key: &'static str, glyph: Icon, enabled: bool, delta: i32| {
        icon_button(theme, glyph, enabled)
            .id(key)
            .size(px(28.0))
            .border_1()
            .border_color(theme.border_strong)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |s, cx| s.increment(id, delta, cx))
            }))
    };
    let count = |n: u32| {
        div()
            .flex()
            .flex_row()
            .items_baseline()
            .gap(px(4.0))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_PAGE_TITLE + 2.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(n.to_string()),
            )
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_faint)
                    .child(format!(
                        "/ {}",
                        total.map_or_else(|| "?".to_string(), |t| t.to_string())
                    )),
            )
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .child(
            // As wide as the last episode needs, so the slider keeps its width while it is
            // dragged from 9 to 10.
            div()
                .relative()
                .flex_none()
                .child(count(total.unwrap_or(watched).max(watched)).invisible())
                .child(count(watched).absolute().top_0().left_0()),
        )
        .child(
            div()
                .id("anime-progress")
                .relative()
                .flex_1()
                .h(px(28.0))
                .flex()
                .items_center()
                .child(
                    div()
                        .w_full()
                        .h(px(6.0))
                        .rounded(px(layout::RADIUS_SM))
                        .bg(ink(0.10))
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(ratio))
                                .rounded(px(layout::RADIUS_SM))
                                .bg(theme.accent),
                        ),
                )
                // Without a known total there is nowhere to slide to.
                .when(slides, |el| {
                    el.cursor_pointer()
                        .child(drag_tracker(
                            slot.clone(),
                            drag.is_some(),
                            cx.entity().downgrade(),
                            AnimePage::progress_moved,
                        ))
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .right(px(KNOB))
                                .flex()
                                .items_center()
                                .child(
                                    div()
                                        .relative()
                                        .left(gpui::relative(ratio))
                                        .size(px(KNOB))
                                        .flex_none()
                                        .rounded_full()
                                        .bg(theme.accent)
                                        .shadow_sm(),
                                ),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                this.progress_drag = Some((id, watched));
                                this.progress_moved(ev.position, false, window, cx);
                            }),
                        )
                }),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(layout::SPACE_XS))
                .child(step("anime-dec", Icon::Minus, watched > 0, -1))
                .child(step(
                    "anime-inc",
                    Icon::Plus,
                    total.is_none_or(|t| watched < t),
                    1,
                )),
        )
}

impl AnimePage {
    /// The progress slider follows the pointer; the list changes once, on release.
    fn progress_moved(
        &mut self,
        at: Point<Pixels>,
        done: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((id, shown)) = self.progress_drag else {
            return;
        };
        if done {
            // What was shown is what is saved, even if the release lands a pixel further.
            self.progress_drag = None;
            self.state.update(cx, |s, cx| s.set_episode(id, shown, cx));
            cx.notify();
            return;
        }
        let total = self
            .state
            .read(cx)
            .row(id)
            .and_then(|r| r.anime.total_episodes());
        let (Some(bounds), Some(total)) = (self.progress_slot.get(), total) else {
            self.progress_drag = None;
            return;
        };
        let n = episode_at(fraction(at.x, bounds, KNOB / 2.0), total);
        self.progress_drag = Some((id, n));
        cx.notify();
    }

    /// The folded part of the list panel: dates, rewatches, notes and removal.
    fn entry_details(
        &mut self,
        theme: &Theme,
        id: AnimeId,
        row: &crate::state::Row,
        cx: &mut Context<Self>,
    ) -> Div {
        let repeat = row.entry.repeat;
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(10.0))
                    .child(self.entry_date(theme, id, "Started", row.entry.started_at, true, cx))
                    .child(self.entry_date(
                        theme,
                        id,
                        "Completed",
                        row.entry.completed_at,
                        false,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .child(match repeat {
                        0 => "Not rewatched".to_string(),
                        1 => "Rewatched once".to_string(),
                        n => format!("Rewatched {n} times"),
                    })
                    .child(rewatch_button(theme, id, &row.entry, cx)),
            )
            .child(labelled(
                theme,
                "Notes",
                text_input(theme, &self.form.notes).into_any_element(),
            ))
            .child(
                div().flex().flex_row().child(
                    btn_ghost_danger(theme, "Remove from list")
                        .id("anime-remove")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            // A pending notes save must not bring the entry back.
                            this.notes_dirty = None;
                            this.state.update(cx, |s, cx| s.remove(id, cx));
                        })),
                ),
            )
    }

    /// One labelled date of the entry: when it was started (`start`) or completed.
    fn entry_date(
        &self,
        theme: &Theme,
        id: AnimeId,
        label: &'static str,
        value: seiton_core::FuzzyDate,
        start: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = if start {
            "anime-started"
        } else {
            "anime-completed"
        };
        let open = self.dates.view(key);
        // Share the panel's inner width evenly instead of wrapping a pair of fixed fields (#348).
        let field = date_field(
            theme,
            key,
            open,
            value,
            "Not set",
            |this: &mut Self| &mut this.dates,
            move |this, d, _, cx| {
                this.state.update(cx, |s, cx| {
                    s.edit_entry(
                        id,
                        |e| {
                            if start {
                                e.started_at = d;
                            } else {
                                e.completed_at = d;
                            }
                        },
                        cx,
                    )
                })
            },
            cx,
        );
        labelled(theme, label, field).flex_1().min_w_0()
    }

    /// SYNC-11: a short chip for the panel header, plus a warning box when AniList refused
    /// the last change. Offline and rate-limited changes are only waiting, not failed: the
    /// sync engine does not record an error for them.
    fn sync_state(
        &self,
        theme: &Theme,
        id: AnimeId,
        queued: Option<&QueueItem>,
        now: i64,
        cx: &mut Context<Self>,
    ) -> (Div, Option<Div>) {
        // Signed out there is nothing to be in sync with: no claim either way.
        let signed_in = self.state.read(cx).viewer.is_some();
        let chip = |color: gpui::Hsla, glyph: Icon, text: &'static str| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(color)
                .child(icon(glyph).size(px(12.0)).text_color(color))
                .child(text)
        };
        match queued {
            None if !signed_in => (div(), None),
            None => (chip(theme.text_faint, Icon::Check, "Synced"), None),
            Some(q) if q.in_flight => (chip(theme.text_muted, Icon::Sync, "Sending\u{2026}"), None),
            Some(q) if q.last_error.is_some() => {
                let error = q.last_error.clone().unwrap_or_default();
                // #55: a stuck change is not retried; the next sync restores AniList's version.
                let next = if q.failed_permanently {
                    "replaced on next sync".to_string()
                } else {
                    format!("retry {}", format_relative_time(q.next_attempt_at, now, ""))
                };
                let warning = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(layout::CONTROL_RADIUS))
                    .bg(theme.warning.opacity(0.12))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.warning)
                    .child(icon(Icon::Warning).size(px(12.0)).text_color(theme.warning))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(format!("{error} \u{b7} {next}")),
                    )
                    .child(
                        btn_ghost(theme, "Retry")
                            .id("anime-retry")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.read(cx).services.sync.retry_now(id);
                                cx.notify();
                            })),
                    );
                (
                    chip(theme.warning, Icon::Warning, "Not synced"),
                    Some(warning),
                )
            }
            Some(_) => (chip(theme.text_muted, Icon::Cloud, "Waiting to sync"), None),
        }
    }

    /// The synopsis; long ones start clamped with a "Show more" toggle.
    fn anime_synopsis(&self, theme: &Theme, anime: &Anime, cx: &mut Context<Self>) -> Option<Div> {
        let synopsis = seiton_core::html::strip_html(&anime.description);
        if synopsis.is_empty() {
            return None;
        }
        let long = synopsis.chars().count() > SYNOPSIS_COLLAPSE_CHARS
            || synopsis.lines().count() > SYNOPSIS_LINES;
        let open = self.synopsis_open;
        let text = div()
            .max_w(px(SYNOPSIS_MAX_W))
            .text_size(ui_size(layout::TEXT_BODY))
            .line_height(ui_size(21.0))
            .text_color(theme.text_muted)
            .when(long && !open, |el| {
                el.line_clamp(SYNOPSIS_LINES).text_ellipsis()
            })
            .child(if long && !open {
                // Collapsed: one paragraph, so the clamp counts wrapped lines only.
                synopsis.split_whitespace().collect::<Vec<_>>().join(" ")
            } else {
                synopsis
            });
        // Show more / less: the new text fades in instead of snapping (MOTION.md 4.10).
        let text = if long {
            text.with_animation(
                ElementId::NamedInteger("synopsis".into(), u64::from(open)),
                seiton_ui::motion::FAST.animation(),
                |el, t| el.opacity(0.4 + 0.6 * t),
            )
            .into_any_element()
        } else {
            text.into_any_element()
        };
        Some(section(theme, "Synopsis").child(text).when(long, |el| {
            el.child(
                div()
                    .id("anime-synopsis-toggle")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.accent)
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.8))
                    .child(if open { "Show less" } else { "Show more" })
                    .child(
                        icon(if open {
                            Icon::ChevronUp
                        } else {
                            Icon::ChevronDown
                        })
                        .size(px(12.0))
                        .text_color(theme.accent),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.synopsis_open = !this.synopsis_open;
                        cx.notify();
                    })),
            )
        }))
    }

    /// MEDIA-09: airing status, duration, dates, studios, popularity, producers, synonyms and
    /// AniList's official/streaming links (without repeating Format, Season, Episodes or Score
    /// from the eyebrow line above the title).
    fn anime_details(&self, theme: &Theme, anime: &Anime, cx: &mut Context<Self>) -> Div {
        let now = AppState::now();
        let mut lines: Vec<(&str, String)> = vec![(
            "Airing status",
            airing_status_name(anime.status).to_string(),
        )];
        if let Some(d) = anime.duration.filter(|d| *d > 0) {
            lines.push(("Duration", format_duration_minutes(d, "")));
        }
        if let Some(next) = anime.next_airing {
            lines.push((
                "Next",
                format!(
                    "Ep {} \u{b7} {}",
                    next.episode,
                    format_relative_time(next.airing_at, now, "")
                ),
            ));
        }
        if !anime.start_date.is_empty() {
            lines.push((
                "Aired",
                format_date_range(&anime.start_date, &anime.end_date, "?"),
            ));
        }
        let join = |v: &[String], sep: &str| (!v.is_empty()).then(|| v.join(sep));
        if let Some(s) = join(&anime.studios, ", ") {
            lines.push(("Studios", s));
        }
        if let Some(p) = anime.popularity.filter(|p| *p > 0) {
            lines.push((
                "Popularity",
                format!("{} users", format_number(p as i64, "-")),
            ));
        }
        if let Some(s) = join(&anime.producers, ", ") {
            lines.push(("Producers", s));
        }
        // Latin-script names first: they are the ones most readers can use (and most fonts hold).
        let mut synonyms = anime.synonyms.clone();
        synonyms.sort_by_key(|s| !s.is_ascii());
        if let Some(s) = join(&synonyms[..synonyms.len().min(SYNONYMS_SHOWN)], "; ") {
            let more = synonyms.len().saturating_sub(SYNONYMS_SHOWN);
            lines.push((
                "Synonyms",
                if more > 0 {
                    format!("{s} (+{more})")
                } else {
                    s
                },
            ));
        }
        let links = detail_links(self.links.get(&anime.id).map(Vec::as_slice).unwrap_or(&[]));
        let link_row = (!links.is_empty()).then(|| {
            let text = theme.text;
            div()
                .flex()
                .flex_row()
                .gap(px(12.0))
                .text_size(ui_size(layout::TEXT_SMALL))
                .child(
                    div()
                        .w(px(92.0))
                        .flex_none()
                        .text_color(theme.text_faint)
                        .child("Links"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap_x(px(12.0))
                        .gap_y(px(2.0))
                        .children(links.into_iter().enumerate().map(|(i, l)| {
                            let url = l.url.clone();
                            let site = l.site.clone();
                            div()
                                .id(("anime-link", i))
                                .text_color(theme.accent)
                                .cursor_pointer()
                                .hover(move |s| s.text_color(text))
                                .child(site)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.open_url(&url);
                                }))
                        })),
                )
        });
        section(theme, "Details")
            .gap(px(9.0))
            .children(lines.into_iter().map(|(k, v)| info_line(theme, k, v)))
            .children(link_row)
    }

    /// Prequel, sequel and the other related anime with their covers when known; each opens
    /// its page.
    fn anime_relations(
        &mut self,
        theme: &Theme,
        anime: &Anime,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if anime.relations.is_empty() {
            return None;
        }
        let state = self.state.read(cx);
        let mut rows: Vec<_> = anime
            .relations
            .iter()
            .map(|r| {
                let known = state
                    .row(r.id)
                    .map(|row| row.anime.clone())
                    .or_else(|| self.hints.get(&r.id).cloned());
                // Prefer the user's title choice when the related anime is known locally.
                let title = state
                    .row(r.id)
                    .map(|row| row.title.clone())
                    .or_else(|| known.as_ref().map(|a| state.title_of(a)))
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| match r.title.is_empty() {
                        true => SharedString::from(format!("Anime #{}", r.id)),
                        false => SharedString::from(r.title.clone()),
                    });
                let on_list = state.row(r.id).map(|row| row.entry.status.group());
                (r.clone(), title, on_list, known)
            })
            .collect();
        // The story's own line first; recaps and character specials last.
        rows.sort_by_key(|(r, ..)| relation_rank(r.relation_type));
        let total = rows.len();
        let open = self.relations_open;
        let shown = if open { total } else { RELATIONS_SHOWN };
        let mut list = section(theme, "Related");
        for (i, (rel, title, on_list, known)) in rows.into_iter().take(shown).enumerate() {
            let source = known.as_ref().and_then(|a| self.poster_of(a, cx));
            let caption = [rel.relation_type.name(), format_name(rel.format)]
                .into_iter()
                .filter(|s| !s.is_empty() && *s != "Unknown")
                .collect::<Vec<_>>()
                .join(" · ");
            list = list.child(
                div()
                    .id(("anime-relation", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(6.0))
                    .py(px(5.0))
                    .mx(px(-6.0))
                    .rounded(px(layout::CONTROL_RADIUS))
                    .cursor_pointer()
                    .hover(|s| s.bg(ink(0.05)))
                    .child(poster(theme, ("anime-relation-poster", i), source, 34.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().child(cut_text(title.clone())))
                            .child(
                                div()
                                    .text_size(ui_size(layout::TEXT_SMALL))
                                    .text_color(theme.text_faint)
                                    .child(caption),
                            ),
                    )
                    .when_some(on_list, |el, group| {
                        el.child(
                            div()
                                .flex_none()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(layout::SPACE_XS_SM))
                                .text_size(ui_size(layout::TEXT_SMALL))
                                .text_color(theme.text_muted)
                                .child(status_dot(theme, group, false))
                                .child(group.name()),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.page_anime(rel.id, cx).is_none() {
                            // Enough to show the page until the refresh lands.
                            let mut hint = Anime::new(rel.id);
                            hint.titles.user_preferred = title.to_string();
                            hint.format = rel.format;
                            hint.status = rel.status;
                            this.hint(hint);
                        }
                        cx.emit(AnimePageEvent::OpenDetails(rel.id));
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                            cx.emit(AnimePageEvent::OpenMenu(ContextMenu {
                                anime: rel.id,
                                episode: None,
                                position: ev.position,
                            }))
                        }),
                    ),
            );
        }
        // The synopsis's "Show more" link.
        Some(list.when(total > RELATIONS_SHOWN, |el| {
            el.child(
                div()
                    .id("anime-relations-toggle")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.accent)
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.8))
                    .child(if open {
                        "Show fewer".to_string()
                    } else {
                        format!("Show all {total}")
                    })
                    .child(
                        icon(if open {
                            Icon::ChevronUp
                        } else {
                            Icon::ChevronDown
                        })
                        .size(px(12.0))
                        .text_color(theme.accent),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.relations_open = !this.relations_open;
                        cx.notify();
                    })),
            )
        }))
    }

    /// MEDIA-11: display title, extra names and folder, folded to a one-line summary since
    /// they are set once and rarely changed.
    fn anime_recognition(&self, theme: &Theme, id: AnimeId, cx: &mut Context<Self>) -> Div {
        let open = self.recognition_open;
        let user = self
            .state
            .read(cx)
            .user
            .get(&id)
            .cloned()
            .unwrap_or_default();
        let mut summary: Vec<String> = Vec::new();
        if !user.display_title.is_empty() {
            summary.push("Custom title".into());
        }
        if !user.folder.is_empty() {
            summary.push(format!("Folder: {}", user.folder));
        }
        match user.synonyms.len() {
            0 => {}
            1 => summary.push("1 synonym".into()),
            n => summary.push(format!("{n} synonyms")),
        }
        let summary = (!summary.is_empty()).then(|| summary.join(" \u{b7} "));
        let form = &self.form;
        let field = |label: &str, input: &Entity<InputState>| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_faint)
                        .child(SharedString::from(label.to_string())),
                )
                .child(text_input(theme, input))
        };
        let header = div()
            .id("anime-recognition-toggle")
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .cursor_pointer()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child("Title & files"),
                    )
                    .when_some(summary, |el, s| {
                        el.child(
                            div()
                                .text_size(ui_size(layout::TEXT_SMALL))
                                .text_color(theme.text_faint)
                                .truncate()
                                .child(cut_text(s)),
                        )
                    }),
            )
            .child(
                icon(if open {
                    Icon::ChevronUp
                } else {
                    Icon::ChevronDown
                })
                .size(px(14.0))
                .text_color(theme.text_faint),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.recognition_open = !this.recognition_open;
                cx.notify();
            }));
        card(theme).child(header).when(open, |el| {
            el.child(field("Display title", &form.display_title))
                .child(field("Synonyms", &form.synonyms))
                .child(field("Folder", &form.folder))
        })
    }
}

/// Official site and streaming links only (drops social accounts and third-party databases),
/// deduplicated by site name.
fn detail_links(links: &[seiton_anilist::ExternalLink]) -> Vec<&seiton_anilist::ExternalLink> {
    let mut seen = std::collections::HashSet::new();
    links
        .iter()
        .filter(|l| {
            seiton_core::links::is_web_url(&l.url)
                && (l.kind.eq_ignore_ascii_case("STREAMING")
                    || l.site.eq_ignore_ascii_case("Official Site"))
        })
        .filter(|l| seen.insert(l.site.to_ascii_lowercase()))
        .collect()
}

/// The tags AniList lists for the anime (spoilers as the settings allow).
fn anime_tags(theme: &Theme, anime: &Anime, cx: &mut Context<AnimePage>) -> Option<Div> {
    let tags: Vec<String> = anime.visible_tags().map(|t| t.name.clone()).collect();
    (!tags.is_empty())
        .then(|| section(theme, "Tags").child(chips(theme, "anime-tag", tags, true, cx)))
}

/// A ghost button with a leading icon (#348): matches the primary and icon buttons' height.
fn action_button(theme: &Theme, glyph: Icon, label: impl Into<SharedString>) -> Div {
    btn_ghost(theme, "").gap_0().child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(icon(glyph).size(px(14.0)))
            .child(label.into()),
    )
}

fn chips(
    theme: &Theme,
    id_prefix: &'static str,
    items: impl IntoIterator<Item = String>,
    is_tag: bool,
    cx: &mut Context<AnimePage>,
) -> Div {
    let text = theme.text;
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(layout::SPACE_XS_SM))
        .children(items.into_iter().enumerate().map(|(i, label)| {
            let value = label.clone();
            div()
                .id((id_prefix, i))
                .px(px(layout::SPACE_SM_MD))
                .py(px(layout::SPACE_2XS))
                .rounded_full()
                .bg(wash(wash_level::HOVER))
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .cursor_pointer()
                .hover(move |s| s.bg(wash(wash_level::PRESSED)).text_color(text))
                .child(label)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(if is_tag {
                        AnimePageEvent::SearchTag(value.clone())
                    } else {
                        AnimePageEvent::SearchGenre(value.clone())
                    });
                }))
        }))
}

/// A section whose heading row also carries a short note on the right.
pub(super) fn section_with(theme: &Theme, title: &str, aside: impl gpui::IntoElement) -> Div {
    div().flex().flex_col().gap(px(10.0)).min_w_0().child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(section_title(theme, title))
            .child(aside),
    )
}

/// A page section without a frame: its heading over the content.
pub(super) fn section(theme: &Theme, title: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .min_w_0()
        .child(section_title(theme, title))
}

/// Romaji/English/native titles other than the one shown.
fn alt_titles(t: &Titles, shown: &str) -> Vec<String> {
    [&t.romaji, &t.english, &t.native]
        .into_iter()
        .filter(|s| !s.is_empty() && s.as_str() != shown)
        .cloned()
        .collect()
}

/// A page section: rounded card with a hairline border.
pub(super) fn card(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .p(px(16.0))
        .rounded(px(layout::PANEL_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_card)
}

fn info_line(theme: &Theme, label: &str, value: String) -> Div {
    div()
        .flex()
        .flex_row()
        .gap(px(12.0))
        .text_size(ui_size(layout::TEXT_SMALL))
        .child(
            div()
                .w(px(92.0))
                .flex_none()
                .text_color(theme.text_faint)
                .child(SharedString::from(label.to_string())),
        )
        .child(div().flex_1().min_w_0().text_color(theme.text).child(value))
}

/// Where a relation sits in the Related card: the story's own line, its sources and
/// alternatives, then extras.
fn relation_rank(t: RelationType) -> u8 {
    match t {
        RelationType::Prequel => 0,
        RelationType::Sequel => 1,
        RelationType::Parent => 2,
        RelationType::Source | RelationType::Adaptation => 3,
        RelationType::Alternative => 4,
        RelationType::SpinOff => 5,
        RelationType::SideStory => 6,
        RelationType::Compilation | RelationType::Contains => 7,
        RelationType::Summary => 8,
        RelationType::Character => 9,
        RelationType::Other => 10,
    }
}

/// The main column's width beside the side column: the page less its gutters, the gap and
/// the side column.
fn main_column_w(page_w: f32) -> f32 {
    (page_w - 2.0 * layout::PAGE_GUTTER - COLUMN_GAP - PANEL_W).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #429: opening another anime with the caret in a field never leaves the text of the one
    /// before in it.
    #[test]
    fn another_anime_fills_every_field() {
        for (typed, focused) in [(false, false), (true, false), (false, true), (true, true)] {
            assert!(refills(true, typed, focused));
            assert_eq!(refills(false, typed, focused), !typed && !focused);
        }
    }

    /// #429: what was changed elsewhere meanwhile is not saved over.
    #[test]
    fn only_typed_fields_are_saved() {
        let user = |title: &str, folder: &str| AnimeUserSettings {
            display_title: title.into(),
            synonyms: vec![title.into()],
            folder: folder.into(),
        };
        let typed = TypedFields {
            title: true,
            ..Default::default()
        };
        let saved = typed.over(&user("old", "/new"), user("typed", "/stale"));
        assert_eq!(saved.display_title, "typed");
        assert_eq!(saved.synonyms, ["old"]);
        assert_eq!(saved.folder, "/new");
    }

    /// A download saves a folder in the store and notifies the app; reloading the row brings
    /// that folder into `AppState.user`, so a later title edit on the open anime page keeps it.
    #[test]
    fn title_edit_after_download_keeps_saved_folder() {
        use crate::list_rows::{ListSnapshot, index, patch};
        use seiton_core::{Anime, ListEntry, TitleLanguage};
        use seiton_store::Store;

        let store = Store::open_in_memory().unwrap();
        let listed = AnimeId(1);
        let unlisted = AnimeId(2);
        let mut a1 = Anime::new(listed);
        a1.titles.romaji = "Frieren".into();
        store.upsert_anime(&a1, 1).unwrap();
        store
            .replace_list_from_server(&[ListEntry::new(listed)])
            .unwrap();

        let (mut user, mut rows) = ListSnapshot::read(&store)
            .unwrap()
            .build(TitleLanguage::Romaji);
        let mut row_index = index(&rows);
        assert!(!user.contains_key(&listed));

        // Service saves a new folder for both a listed and an unlisted anime.
        for (id, path) in [(listed, "/anime/Frieren"), (unlisted, "/anime/Other")] {
            let assigned = AnimeUserSettings {
                folder: path.into(),
                ..Default::default()
            };
            store.set_anime_user(id, &assigned).unwrap();
            let fresh = ListSnapshot::read_some(&store, &[id]).unwrap();
            patch(
                &mut user,
                &mut rows,
                &mut row_index,
                &[id],
                fresh,
                TitleLanguage::Romaji,
            );
            assert_eq!(user.get(&id).map(|u| u.folder.as_str()), Some(path));
        }

        // User edits only the display title on the open anime page (form still had empty folder).
        let current = user.get(&listed).cloned().unwrap_or_default();
        let typed = TypedFields {
            title: true,
            ..Default::default()
        };
        let form = AnimeUserSettings {
            display_title: "My Frieren".into(),
            synonyms: Vec::new(),
            folder: String::new(),
        };
        let merged = typed.over(&current, form);
        store.set_anime_user(listed, &merged).unwrap();

        let stored = store.get_anime_user(listed).unwrap().unwrap();
        assert_eq!(stored.display_title, "My Frieren");
        assert_eq!(stored.folder, "/anime/Frieren");
    }

    #[test]
    fn related_entries_put_the_story_line_first() {
        use RelationType::*;
        let mut types = vec![
            SideStory, Summary, Sequel, Character, Other, Prequel, SpinOff,
        ];
        types.sort_by_key(|t| relation_rank(*t));
        assert_eq!(
            types,
            [
                Prequel, Sequel, SpinOff, SideStory, Summary, Character, Other
            ]
        );
    }

    #[test]
    fn the_main_column_takes_what_the_side_column_leaves() {
        // 1200 = 36 + main + 48 + 300 + 36.
        assert_eq!(main_column_w(1200.0), 780.0);
        assert_eq!(main_column_w(SIDE_COLUMN_MIN_W), SIDE_COLUMN_MIN_W - 420.0);
        assert_eq!(main_column_w(100.0), 0.0);
    }

    #[test]
    fn alternative_titles_skip_the_shown_one() {
        let t = Titles {
            romaji: "Sousou no Frieren".into(),
            english: "Frieren".into(),
            native: String::new(),
            user_preferred: String::new(),
        };
        assert_eq!(alt_titles(&t, "Frieren"), vec!["Sousou no Frieren"]);
    }

    #[test]
    fn detail_links_keep_only_official_site_and_streaming() {
        let link = |site: &str, url: &str, kind: &str| seiton_anilist::ExternalLink {
            site: site.into(),
            url: url.into(),
            kind: kind.into(),
        };
        let input = vec![
            link("Official Site", "https://frieren-anime.jp/", "INFO"),
            link("Twitter", "https://twitter.com/anime_frieren", "SOCIAL"),
            link("Instagram", "https://instagram.com/frieren", "SOCIAL"),
            link(
                "Crunchyroll",
                "https://crunchyroll.com/frieren",
                "STREAMING",
            ),
            link(
                "Crunchyroll",
                "https://crunchyroll.com/frieren-dup",
                "STREAMING",
            ),
            link("Netflix", "https://netflix.com/title/123", "STREAMING"),
            link("Wikipedia", "https://en.wikipedia.org/wiki/Frieren", "INFO"),
            link("Bad", "javascript:alert(1)", "STREAMING"),
        ];
        let kept: Vec<&str> = detail_links(&input)
            .into_iter()
            .map(|l| l.site.as_str())
            .collect();
        assert_eq!(kept, ["Official Site", "Crunchyroll", "Netflix"]);
    }

    #[test]
    fn the_slider_reaches_both_ends_and_rounds_to_the_nearest_episode() {
        assert_eq!(episode_at(0.0, 13), 0);
        assert_eq!(episode_at(1.0, 13), 13);
        assert_eq!(episode_at(0.5, 24), 12);
        assert_eq!(episode_at(0.49, 1), 0);
        assert_eq!(episode_at(0.51, 1), 1);
    }
}
