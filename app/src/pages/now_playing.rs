//! Now Playing page (NAV-12): what mpv is playing, in the anime page's visual language. A
//! hero with the blurred cover, poster, episode and playback (the update point marked on the
//! bar), a panel with the list update it will cause and its actions, candidates when the
//! media was not recognized (NP-12), and a folded Details card with the file, parse and match
//! (#28). The bar under the content stays the compact view.
//!
//! The page is its own view (#299): it asks the [`Shell`] for app-wide things (the anime page,
//! the search, off-list anime) through [`NowPlayingEvent`]s.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, ImageSource, InteractiveElement as _,
    IntoElement, ObjectFit, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, img,
    linear_color_stop, linear_gradient, prelude::FluentBuilder as _, px,
};
use seiton_core::format::{format_name, list_status_name};
use seiton_core::{Anime, AnimeId};
use seiton_mapping::AnimeMapping;
use seiton_player::{ConfirmReason, DenyReason, Phase};
use seiton_store::QueueItem;
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::frost::faded_out;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, ink, layout};
use seiton_ui::typography::{MONO_FONT, ui_size};

use super::anime_item::{Collections, ItemHost};
use super::cards::CardHost as _;
use super::play_menu::Confidence;
use super::up_next::idle_queue;
use super::{empty_state, section_title};
use crate::playing::Recognized;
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

/// Plain-language session phase.
pub fn phase_text(phase: Phase) -> String {
    let clock = |s: u32| format!("{}:{:02}", s / 60, s % 60);
    match phase {
        Phase::Idle => "Waiting".into(),
        Phase::Countdown { remaining, paused } => {
            if paused {
                format!("Paused, updating in {}", clock(remaining))
            } else {
                format!("Updating in {}", clock(remaining))
            }
        }
        Phase::Watching { percent } => format!("Updates at {percent}% watched"),
        Phase::WaitingForClose => "Updates when mpv closes".into(),
        Phase::Confirming(ConfirmReason::SkipsAhead) => {
            "Skips ahead of your progress: waiting for confirmation".into()
        }
        Phase::Confirming(ConfirmReason::Asked) => "Waiting for confirmation".into(),
        Phase::Committed => "List updated".into(),
        Phase::Cancelled => "Update cancelled".into(),
        Phase::Denied(r) => match r {
            DenyReason::AlreadyWatched => "Not updated: already watched",
            DenyReason::InvalidEpisode => "Not updated: not a list episode",
            DenyReason::OutsideLibrary => "Not updated: outside your library folders",
            DenyReason::SkipsAhead => "Not updated: skips ahead",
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
        0 => Some(format!("Episode {first} would be marked watched too.")),
        1 => Some(format!(
            "Episodes {first} and {last} would be marked watched too."
        )),
        _ => Some(format!(
            "Episodes {first} to {last} would be marked watched too."
        )),
    }
}

/// What the page shows, read from the state once per frame.
struct Playing {
    connected: bool,
    /// mpv still has the file open (the session can outlive it, #120).
    open: bool,
    phase: Phase,
    recognized: Option<Recognized>,
    unrecognized: bool,
    position: Option<(f64, f64)>,
    path: Option<String>,
    media_title: Option<String>,
    /// File name, else mpv's media title.
    name: String,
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
    /// The Details section is expanded.
    details_open: bool,
    /// AniZip episode titles of the anime playing (`None` while loading or when there is no
    /// mapping).
    mapping: Option<(AnimeId, Option<Arc<AnimeMapping>>)>,
    /// For the shared item helpers; a plain page never has a selection.
    items: Collections,
    /// The anime whose context menu the Shell shows, as it last handed it over.
    menu_anime: Option<AnimeId>,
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
            self.search.update(cx, |i, cx| i.set_value(q, window, cx));
            self.on_search_enter(false, cx);
        }
    }
}

impl NowPlayingPage {
    pub fn new(state: Entity<AppState>, scroll: ScrollHandle, cx: &mut Context<Self>) -> Self {
        // The session, the list, posters and the player live in `AppState`; its ticker
        // notifies once a second while something is tracked.
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        Self {
            state,
            scroll,
            details_open: false,
            mapping: None,
            items: Collections::default(),
            menu_anime: None,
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
        let (path, media_title) = now.media.clone().unwrap_or((None, None));
        let name = path
            .as_deref()
            .and_then(|p| std::path::Path::new(p).file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .or(media_title.clone())
            .unwrap_or_default();
        let p = Playing {
            connected: now.connected,
            open: now.media.is_some(),
            phase: now.phase(),
            recognized: now.recognized.clone(),
            unrecognized: now.unrecognized.is_some(),
            position: now.position,
            path,
            media_title,
            name,
        };
        let detection = state.settings.recognition.detection_enabled;

        if p.recognized.is_none() && !p.unrecognized {
            let next = self.continue_card(&theme, cx);
            let open = |this: &mut Self, id, cx: &mut Context<Self>| this.open_details(id, cx);
            let shelf = idle_queue(&self.state, &theme, open, cx);
            return seiton_ui::scroll::scroll_column(
                "np-idle-scroll",
                &self.scroll,
                nothing_playing(&theme, p.connected, detection, next, shelf),
            )
            .into_any_element();
        }
        let hero = match p.recognized.clone() {
            Some(r) => self.np_hero(&theme, &p, &r, cx),
            None => self.np_unrecognized_hero(&theme, &p, cx),
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(32.0))
            .px(px(PAGE_PAD))
            .pt(px(40.0))
            .pb(px(36.0))
            .when(p.unrecognized, |el| {
                el.child(self.np_candidates(&theme, cx))
            })
            .child(self.np_details(&theme, &p, cx));
        seiton_ui::scroll::scroll_column(
            "np-scroll",
            &self.scroll,
            div().flex().flex_col().child(hero).child(body),
        )
        .into_any_element()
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
        let paused = matches!(p.phase, Phase::Countdown { paused: true, .. });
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
        let ident = ident_column()
            .child(live_line(theme, p.open, paused))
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
            .children(p.position.map(|(t, d)| playback(theme, t, d, marker)));
        let panel = self.np_update_panel(theme, p, r, cx);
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
        let paused = matches!(p.phase, Phase::Countdown { paused: true, .. });
        let ident = ident_column()
            .child(live_line(theme, p.open, paused))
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
            .children(p.position.map(|(t, d)| playback(theme, t, d, None)));
        let panel = panel_frame(theme)
            .child(panel_head(theme, "Which anime is this?", None))
            .child(quiet(
                theme,
                "Pick it below, or right-click it in your list and choose \"This is what's \
                 playing\". Your list updates once it is matched.",
            ))
            .child(
                div().flex().flex_row().child(
                    outline(theme, "Search for more")
                        .id("np-page-search-more")
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(NowPlayingEvent::SearchForMore);
                        })),
                ),
            );
        hero_frame(theme, None, placeholder.into_any_element(), ident, panel)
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
            Some(at) => format!("Your list stays at {at} / {total}."),
            None => "It is not on your list.".to_string(),
        };

        let panel = panel_frame(theme);
        match p.phase {
            Phase::Countdown { .. } | Phase::Watching { .. } | Phase::WaitingForClose => {
                let paused = matches!(p.phase, Phase::Countdown { paused: true, .. });
                panel
                    .child(panel_head(theme, "List update", None))
                    .child(change_line(theme, progress, n, &total, new_status))
                    .child(when_line(theme, Icon::History, phase_text(p.phase)))
                    .when(paused, |el| {
                        el.child(quiet(theme, "Counting resumes when mpv plays."))
                    })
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
                    )
            }
            Phase::Confirming(reason) => {
                // A question for the user, not a warning (NP-03).
                let (title, detail) = match reason {
                    ConfirmReason::SkipsAhead => (
                        format!("Episode {n} skips ahead of your progress"),
                        progress.and_then(|at| skipped_text(at, n)),
                    ),
                    ConfirmReason::Asked => ("Update your list?".to_string(), None),
                };
                let asked = matches!(reason, ConfirmReason::Asked);
                panel
                    .child(panel_head(theme, "List update", None))
                    .child(change_line(theme, progress, n, &total, new_status))
                    .child(ask_box(theme, title, detail))
                    .child(
                        button_row()
                            .flex_wrap()
                            .child(
                                btn_primary(theme, format!("Update to {n}"))
                                    .flex_1()
                                    .id("np-page-confirm")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.state.update(cx, |s, cx| s.accept_update(cx))
                                    })),
                            )
                            .when(asked && new_status.is_some(), |el| {
                                el.child(
                                    btn_ghost(theme, "Keep status").id("np-page-keep").on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.state
                                                .update(cx, |s, cx| s.accept_update_keep_status(cx))
                                        }),
                                    ),
                                )
                            })
                            .when(asked, |el| {
                                el.child(
                                    btn_ghost(theme, "Update, don't ask again")
                                        .id("np-page-dont-ask")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.state
                                                .update(cx, |s, cx| s.accept_update_dont_ask(cx))
                                        })),
                                )
                            })
                            .child(btn_ghost(theme, "Ignore").id("np-page-ignore").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |s, cx| s.cancel_update(cx))
                                }),
                            )),
                    )
            }
            Phase::Committed => {
                let (queued, next_file) = {
                    let state = self.state.read(cx);
                    (
                        state.queue_item(id).cloned(),
                        state
                            .library()
                            .is_some_and(|l| l.find_episode(id, n + 1).is_some()),
                    )
                };
                let has_next = next_file && r.total.is_none_or(|t| n < t);
                let status = row.as_ref().map(|row| {
                    format!(
                        "{} · {} / {total}",
                        list_status_name(row.entry.status),
                        row.entry.progress
                    )
                });
                let next_caption = match self.np_mapped_title(id, n + 1) {
                    Some(t) => format!("{t} · in your library"),
                    None => "In your library".to_string(),
                };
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
                            .gap(px(8.0))
                            .text_size(ui_size(layout::TEXT_TITLE))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(icon(Icon::Check).size(px(16.0)).text_color(theme.success))
                            .child(format!("List updated to episode {n}")),
                    )
                    .children(status.map(|s| quiet(theme, s)))
                    .when(has_next, |el| {
                        el.child(
                            div()
                                .pt(px(14.0))
                                .border_t_1()
                                .border_color(theme.border)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .text_size(ui_size(layout::TEXT_BODY))
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .child(format!("Up next: Episode {}", n + 1)),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(ui_size(layout::TEXT_SMALL))
                                                .text_color(theme.text_faint)
                                                .child(next_caption),
                                        ),
                                )
                                // LIBR-04: the same as Play next on the list.
                                .child(
                                    div()
                                        .id("np-page-play-next")
                                        .flex_none()
                                        .size(px(30.0))
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .bg(theme.solid)
                                        .hover(|s| s.opacity(0.9))
                                        .child(
                                            icon(Icon::Play)
                                                .size(px(12.0))
                                                .text_color(theme.on_solid),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.state.update(cx, |s, cx| s.play_next(id, cx))
                                        })),
                                ),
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
                .child(quiet(theme, "Waiting for mpv.")),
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
                    .child("No similar anime on your list. Try \"Search for more\"."),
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
                                    .child(title),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(ui_size(layout::TEXT_SMALL))
                                    .text_color(theme.text_faint)
                                    .child(caption),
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

    /// Details (#28): folded to one line; opened, the playback and the recognition.
    fn np_details(&mut self, theme: &Theme, p: &Playing, cx: &mut Context<Self>) -> Div {
        let open = self.details_open;
        let mpv = if p.connected {
            "mpv connected"
        } else {
            "mpv not running"
        };
        let header = div()
            .id("np-page-details-toggle")
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .px(px(16.0))
            .py(px(14.0))
            .cursor_pointer()
            .child(icon(Icon::Info).size(px(14.0)).text_color(theme.text_faint))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_BODY))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child("Details"),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .child(if p.name.is_empty() {
                                mpv.to_string()
                            } else {
                                format!("{mpv} \u{b7} {}", p.name)
                            }),
                    ),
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
                this.details_open = !this.details_open;
                cx.notify();
            }));
        let card = div()
            .flex()
            .flex_col()
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .child(header);
        if !open {
            return card;
        }

        let parsed = seiton_matching::ParsedData::parse(&p.name);
        let or_dash = |s: &str| {
            if s.is_empty() {
                "-".to_string()
            } else {
                s.to_string()
            }
        };
        let episode = if parsed.episode_range.is_empty() {
            or_dash(&parsed.episode)
        } else {
            parsed.episode_range.join("-")
        };
        let matched = match &p.recognized {
            Some(r) => format!("{} (AniList #{})", r.title, r.anime_id.0),
            None => "Not recognized".into(),
        };
        let mut playback_rows = vec![(
            "mpv",
            if p.connected {
                "Connected"
            } else {
                "Not running"
            }
            .to_string(),
            false,
        )];
        if let Some(path) = &p.path {
            playback_rows.push(("File", path.clone(), true));
        }
        if let Some(title) = &p.media_title {
            playback_rows.push(("Media title", title.clone(), true));
        }
        let recognition_rows = vec![
            ("Parsed title", or_dash(&parsed.title), false),
            ("Episode", episode, false),
            ("Season", or_dash(&parsed.season), false),
            ("Release group", or_dash(&parsed.release_group), false),
            ("Matched anime", matched, false),
        ];
        card.child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(28.0))
                .px(px(16.0))
                .pt(px(4.0))
                .pb(px(18.0))
                .child(facts(theme, "Playback", playback_rows))
                .child(facts(theme, "Recognition", recognition_rows)),
        )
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

    /// Idle Now Playing is not a dead end (UX.md N6): the episode Home would offer next,
    /// preferring one already on disk.
    fn continue_card(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (anime, next, on_disk) = {
            let state = self.state.read(cx);
            let mut rows: Vec<_> = state
                .rows_in(seiton_core::ListGroup::Watching)
                .cloned()
                .collect();
            rows.sort_by_key(|r| std::cmp::Reverse(r.entry.updated_at));
            let pick = |r: &Arc<crate::state::Row>| {
                let total = r.anime.total_episodes();
                let next = seiton_library::next_episode_number(Some(&r.entry), total);
                let unfinished = total.is_none_or(|t| r.entry.progress < t);
                let on_disk = state.available_episodes(r.anime.id).contains(&next);
                unfinished.then_some((r.anime.clone(), next, on_disk))
            };
            let mut candidates = rows.iter().filter_map(pick);
            let all: Vec<_> = candidates.by_ref().take(20).collect();
            all.iter()
                .find(|(_, _, on_disk)| *on_disk)
                .or(all.first())
                .cloned()?
        };
        let id = anime.id;
        let title = self.state.read(cx).title_of(&anime);
        let cover = crate::posters::poster_for(&self.state, &anime, cx);
        let ratio = anime
            .total_episodes()
            .filter(|t| *t > 0)
            .map(|t| next.saturating_sub(1) as f32 / t as f32);
        let button = if on_disk {
            btn_primary(theme, format!("Play episode {next}"))
                .id("np-continue-play")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |s, cx| s.play_next(id, cx));
                }))
        } else {
            btn_ghost(theme, "Open anime page")
                .id("np-continue-open")
                .on_click(cx.listener(move |this, _, _, cx| this.open_details(id, cx)))
        };
        let card = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_XL))
            .p(px(layout::SPACE_LG))
            .rounded(px(layout::CARD_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .child(poster(theme, "np-continue-poster", cover, 104.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(layout::SPACE_SM))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_TINY))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_faint)
                            .child(seiton_ui::menu::tracked_upper("Pick up where you left off")),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(ui_size(layout::TEXT_SECTION))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_muted)
                            .child(if on_disk {
                                format!("Next: episode {next} \u{b7} on disk")
                            } else {
                                format!("Next: episode {next}")
                            }),
                    )
                    .when_some(ratio, |el, ratio| {
                        el.child(
                            div().h(px(4.0)).rounded_full().bg(ink(0.10)).child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(ratio.clamp(0.0, 1.0)))
                                    .rounded_full()
                                    .bg(theme.accent_strong),
                            ),
                        )
                    })
                    .child(div().pt(px(layout::SPACE_XS)).flex().child(button)),
            )
            .into_any_element();
        Some(card)
    }
}

/// The player's state as a small labelled chip: the one thing this page must make obvious.
fn player_chip(theme: &Theme, connected: bool) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(10.0))
        .py(px(layout::SPACE_XS))
        .rounded_full()
        .border_1()
        .border_color(theme.border_strong)
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.text_muted)
        .child(div().size(px(6.0)).rounded_full().bg(if connected {
            theme.success
        } else {
            theme.text_faint
        }))
        .child(if connected {
            "mpv is open"
        } else {
            "mpv is not running"
        })
}

/// The empty page: the art of what is next, whether mpv is open, and one way to start.
/// What the player is doing and how a file gets here: the other half of the idle page.
fn player_card(theme: &Theme, connected: bool, detection: bool) -> Div {
    let note = match (detection, connected) {
        (false, _) => "Detection is turned off in Settings > Playback.",
        (true, true) => "Waiting for a file. It shows up here as soon as mpv plays one.",
        (true, false) => "Play an episode from any page and it shows up here.",
    };
    div()
        .w(px(280.0))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(layout::SPACE_MD))
        .p(px(layout::SPACE_XL))
        .rounded(px(layout::CARD_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_card)
        .child(
            div()
                .text_size(ui_size(layout::TEXT_TINY))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_faint)
                .child(seiton_ui::menu::tracked_upper("Player")),
        )
        .child(div().flex().child(player_chip(theme, connected)))
        .child(
            div()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .child(note),
        )
}

fn nothing_playing(
    theme: &Theme,
    connected: bool,
    detection: bool,
    next: Option<AnyElement>,
    shelf: Option<Div>,
) -> Div {
    // Only say something when the user can act on it.
    let hint = if detection {
        ""
    } else {
        "Detection is turned off in Settings > Playback."
    };
    let Some(card) = next else {
        return div()
            .h(px(560.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(layout::SPACE_MD))
            .child(empty_state(theme, Icon::Play, "Nothing playing", hint).flex_none())
            .child(player_chip(theme, connected));
    };
    div()
        .px(px(PAGE_PAD))
        .pt(px(layout::PAGE_TOP + 8.0))
        .flex()
        .flex_col()
        .gap(px(layout::SPACE_LG))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(layout::SPACE_XS))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child("Now Playing"),
                )
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_BODY))
                        .text_color(theme.text_muted)
                        .child("Nothing playing"),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(layout::SPACE_LG))
                .child(card)
                .child(player_card(theme, connected, detection)),
        )
        .children(shelf.map(|s| {
            div()
                .pt(px(layout::SPACE_XL))
                .pb(px(layout::SPACE_XL))
                .child(s)
        }))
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
    panel: Div,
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
                        .min_w(px(420.0))
                        .flex()
                        .flex_row()
                        .items_end()
                        .gap(px(36.0))
                        .child(poster)
                        .child(ident),
                )
                .child(panel),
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
        .items_end()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_end()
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

/// Playback bar with the time; `marker` marks the percent where the list updates (NP-09).
fn playback(theme: &Theme, t: f64, d: f64, marker: Option<u8>) -> Div {
    let ratio = if d > 0.0 {
        (t / d).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    div()
        .max_w(px(620.0))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .relative()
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
                }),
        )
        .child(
            div()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_faint)
                .child(format!("{} / {}", clock(t), clock(d))),
        )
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
        .items_end()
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
        Some(q) if q.in_flight => (Icon::Sync, "Sending...", theme.text_muted),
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

/// A labelled group of label/value rows in Details.
fn facts(theme: &Theme, heading: &str, rows: Vec<(&'static str, String, bool)>) -> Div {
    let mut col = div()
        .flex_1()
        .min_w(px(280.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(section_title(theme, heading));
    for (label, value, mono) in rows {
        let color = if value == "-" {
            theme.text_faint
        } else if mono {
            theme.text_muted
        } else {
            theme.text
        };
        col = col.child(
            div()
                .flex()
                .flex_row()
                .gap(px(12.0))
                .text_size(ui_size(layout::TEXT_SMALL))
                .child(
                    div()
                        .flex_none()
                        .w(px(110.0))
                        .text_color(theme.text_faint)
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(color)
                        .when(mono, |el| el.font_family(MONO_FONT))
                        .child(value),
                ),
        );
    }
    col
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_read_plainly() {
        assert_eq!(
            phase_text(Phase::Countdown {
                remaining: 75,
                paused: false
            }),
            "Updating in 1:15"
        );
        assert_eq!(
            phase_text(Phase::Watching { percent: 85 }),
            "Updates at 85% watched"
        );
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
            Some("Episode 12 would be marked watched too.")
        );
        assert_eq!(
            skipped_text(11, 14).as_deref(),
            Some("Episodes 12 and 13 would be marked watched too.")
        );
        assert_eq!(
            skipped_text(11, 17).as_deref(),
            Some("Episodes 12 to 16 would be marked watched too.")
        );
    }
}
