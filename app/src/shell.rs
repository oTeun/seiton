//! The root view: titlebar, animated sidebar, inset content card, status strip.

use std::collections::HashMap;

use gpui::{
    AnyElement, AppContext as _, Context, ElementId, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, ListOffset, MouseButton, NavigationDirection,
    ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, point, prelude::FluentBuilder as _,
    px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_core::AnimeId;
use seiton_ui::motion::{Animated, COLLAPSE, EASE_OUT_EXPO, MotionSpec, RESIZE};
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::Typography;
use seiton_ui::typography::ui_size;

/// Smooth morph between Now Playing's center carousel card (`0.0`) and full-window theater (`1.0`).
const THEATER_MOTION: MotionSpec = MotionSpec::new(380, EASE_OUT_EXPO);

use crate::actions::*;
use crate::chrome::Frame;
use crate::nav::Page;
use crate::pages::Step;
use crate::sidebar::LIST_CHILDREN_HEIGHT;
use crate::state::AppState;

pub struct Shell {
    pub(crate) state: Entity<AppState>,
    focus: FocusHandle,
    sidebar_width: Animated,
    list_height: Animated,
    /// Page seen by the last render (`None` before the first, so its load hook runs).
    last_page: Option<Page>,
    pub(crate) scroll: ScrollHandle,
    /// Bumped on every page change; keys the page's entrance (MOTION.md 3.1).
    page_epoch: u64,
    /// Where each page was scrolled when it was left, for Back and Forward (UX.md N3).
    page_scroll: HashMap<Page, Point<Pixels>>,
    list_scroll: HashMap<Page, ListOffset>,
    pub(crate) search: Entity<InputState>,
    pub(crate) titlebar_should_move: bool,
    /// Which select popover is open (by id), if any.
    pub(crate) select_open: Option<&'static str>,
    /// The open date picker popover, if any.
    pub(crate) dates: crate::date_picker::DatePickers,
    /// Lowercased text of the global search box (LIST-08 filter / search query).
    pub(crate) filter: SharedString,
    pub(crate) selected: Option<AnimeId>,
    pub(crate) menu: Option<ContextMenu>,
    /// The releases of an episode, open below its button (#438).
    pub(crate) releases: Option<Entity<crate::pages::releases::Releases>>,
    /// One-time torrent site prompt when playing an undownloaded episode with no site set (#400).
    pub(crate) site_pick: Option<crate::episode_downloads::StreamNeedsProvider>,
    pub(crate) confirm: Option<Confirm>,
    /// Exit animations of the context menu and confirmations (MOTION.md 3.2).
    pub(crate) menu_fx: seiton_ui::motion::Presence<ContextMenu>,
    pub(crate) confirm_fx: seiton_ui::motion::Presence<Confirm>,
    /// The setup helper for mpv and qBittorrent (#291) and its exit animation.
    pub(crate) setup: crate::setup_helper::SetupHelper,
    pub(crate) setup_fx: seiton_ui::motion::Presence<()>,
    pub(crate) pages: crate::pages::PageState,
    /// The Torrents page, its own view (#126).
    pub(crate) torrents: Entity<crate::pages::torrents::TorrentsPage>,
    /// The History page, its own view (#299).
    pub(crate) history: Entity<crate::pages::history::HistoryPage>,
    /// The Statistics page, its own view (#299).
    pub(crate) statistics: Entity<crate::pages::statistics::StatisticsPage>,
    /// The Settings page, its own view (#300).
    pub(crate) settings: Entity<crate::pages::settings::SettingsView>,
    /// The Schedule page, its own view (#299).
    pub(crate) schedule: Entity<crate::pages::schedule::SchedulePage>,
    /// The anime page, its own view (#301).
    pub(crate) anime: Entity<crate::pages::anime::AnimePage>,
    /// The Now Playing page, its own view (#299).
    pub(crate) now_playing: Entity<crate::pages::now_playing::NowPlayingPage>,
    /// Built-in libmpv theater view embedded inside `Page::NowPlaying` (#408).
    pub(crate) player: Entity<crate::pages::player::PlayerPage>,
    /// Animated blend between Now Playing's carousel card (`0.0`) and full-window theater (`1.0`).
    theater_anim: Animated,
    /// Last applied theater target so focus switches cleanly on expand/dock.
    last_theater: bool,
    /// The Anime List and Browse pages, their own view (#302).
    pub(crate) collections: Entity<crate::pages::CollectionPage>,
    /// Home, its own view (#299).
    pub(crate) home: Entity<crate::pages::home::HomePage>,
    /// The sidebar body as a cached view (#126), made on the first render.
    sidebar_body: Option<Entity<ChromeSlot>>,
    /// The sidebar's list height for this frame, read by its [`ChromeSlot`].
    sidebar_list_height: f32,
    /// The sidebar is the icon rail this frame (narrow window, UX.md N3).
    pub(crate) sidebar_rail: bool,
    /// A sidebar resize in progress (G4): where the pointer went down and the width then.
    sidebar_drag: Option<(f32, f32)>,
    /// The touchpad swipe under way (MOTION.md G1).
    pub(crate) swipe: Option<crate::swipe::Swipe>,
    /// The sidebar's sliding selection, in rows (MOTION.md 4.4).
    pub(crate) sidebar_sel: Option<seiton_ui::motion::Animated>,
    /// Where the sidebar's selected row was really laid out (MOTION.md 4.4).
    pub(crate) sidebar_measure: std::rc::Rc<crate::sidebar::SidebarMeasure>,
    /// Search box text per page (NAV-05).
    pub(crate) page_texts: crate::searchbox::PageTexts,
    /// A re-render is scheduled for when the next toast is due to leave.
    message_timer: bool,
    /// Bumped on every bounds change; only the newest pending save writes (SHELL-02).
    pub(crate) geometry_generation: u64,
    first_frame: bool,
    /// The command palette, when open (UI-20).
    pub(crate) palette: Option<crate::palette::Palette>,
    /// The background glow texture (UI-27).
    pub(crate) glow: crate::glow::GlowCache,
}

/// Right-click menu for an anime (MEDIA-01).
#[derive(Clone, Debug)]
pub struct ContextMenu {
    pub anime: AnimeId,
    /// The episode it was opened on, on the Schedule.
    pub episode: Option<crate::pages::releases::EpisodeRef>,
    pub position: Point<Pixels>,
}

/// Removing more entries than this at once asks first; fewer go at once with Undo.
pub const REMOVE_CONFIRM_ABOVE: usize = 10;

/// A pending confirmation (UI-12).
#[derive(Clone, Debug)]
pub enum Confirm {
    /// Removing many entries (more than [`REMOVE_CONFIRM_ABOVE`]).
    Remove {
        ids: Vec<AnimeId>,
    },
    ClearQueue,
    /// HIST-03 "Keep locally": apply the queue to the local list without sending it.
    MergeQueue,
    ClearHistory,
    /// Deleting an episode file from the anime page's episode menu.
    DeleteFile {
        path: std::path::PathBuf,
        label: String,
    },
    /// #243: logging in as `next` while edits made as `previous` are still queued. The token
    /// waits in `SettingsForm::switch_token`.
    SwitchAccount {
        previous: String,
        next: String,
        queued: usize,
    },
    /// Settings > Reset to defaults for one page (#36).
    ResetSettings {
        page: crate::pages::settings::SettingsPage,
    },
}

impl Shell {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Re-render whenever navigation or badges change. The collection pages observe it
        // themselves (#302).
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        Self::watch_posters(&state, cx);
        cx.subscribe(&state, |_, state, _: &crate::playing::PlaybackTick, cx| {
            let now = &state.read(cx).now;
            if now.recognized.is_some() || now.unrecognized.is_some() {
                cx.notify();
            }
        })
        .detach();
        // #413: redraw the mini player in the Now Playing bar on each video frame only when
        // built-in playback is shrunk onto another page.
        cx.subscribe(
            &state,
            |_, state, _: &crate::player_runtime::VideoFrameTick, cx| {
                let s = state.read(cx);
                if s.builtin.active && s.page() != Page::NowPlaying {
                    cx.notify();
                }
            },
        )
        .detach();
        let (collapsed, expanded, sidebar_full) = {
            let s = state.read(cx);
            (s.sidebar_collapsed, s.list_expanded, s.sidebar_width)
        };
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Filter this list"));
        // Track focus for notifications (NP-07) and minimize-to-tray (SHELL-08).
        cx.observe_window_activation(window, |this, window, cx| {
            let active = window.is_window_active();
            this.state.update(cx, |s, cx| {
                s.window_active = active;
                s.follow_countdown(cx);
                // A drive may have been plugged in or out meanwhile.
                if active {
                    s.services.sync.window_activated();
                    s.check_library_folders(cx);
                }
            });
            crate::desktop::after_activation_change(&this.state, window, cx);
            crate::appearance::window_activation_changed(active, cx);
        })
        .detach();
        // UI-11: redraw the Linux caption buttons when the desktop's button layout
        // changes (gpui follows the XDG settings portal in the background).
        cx.observe_button_layout_changed(window, |_, _, cx| cx.notify())
            .detach();
        // Shortcut recording (UI-21) and palette navigation (UI-20) see keys before
        // bindings and the focused input do.
        let weak = cx.weak_entity();
        cx.intercept_keystrokes(move |ev, window, cx| {
            let consumed = weak
                .update(cx, |this, cx| this.intercept_key(&ev.keystroke, window, cx))
                .unwrap_or(false);
            if consumed {
                cx.stop_propagation();
            }
        })
        .detach();
        cx.subscribe_in(
            &search,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => this.search_text_typed(cx),
                InputEvent::PressEnter { secondary, .. } => {
                    this.on_search_enter(*secondary, window, cx)
                }
                _ => {}
            },
        )
        .detach();
        // Notes and recognition fields typed just before the window closes still save (MEDIA-10/11).
        cx.on_release(|this, cx| {
            this.anime.update(cx, |a, cx| {
                a.flush_notes(cx);
                a.flush_recognition(cx);
            })
        })
        .detach();
        // The focused control left the frame (its menu or dialog closed, its page changed):
        // hand focus back to the menu's opener, else to the shell, so the shortcuts and
        // Tab keep working (#14).
        cx.on_focus_lost(window, |this, window, cx| {
            if !seiton_ui::focus::restore(&this.focus, window, cx) {
                this.focus(window, cx);
            }
        })
        .detach();
        let focus = cx.focus_handle();
        let torrents = {
            let state = state.clone();
            cx.new(|cx| crate::pages::torrents::TorrentsPage::new(state, window, cx))
        };
        cx.subscribe_in(&torrents, window, |this, _, ev, _, cx| {
            this.on_page_event(ev.clone(), cx)
        })
        .detach();
        cx.subscribe_in(
            &state,
            window,
            |this, _, ev: &crate::episode_downloads::ReleaseNotFound, window, cx| {
                let anchor = match this.state.read(cx).page() {
                    crate::nav::Page::Schedule => this
                        .schedule
                        .read(cx)
                        .visible_episode_anchor(ev.id, ev.episode, ev.last),
                    crate::nav::Page::Anime(shown) if shown == ev.id => this
                        .anime
                        .read(cx)
                        .visible_episode_anchor(ev.id, ev.episode),
                    crate::nav::Page::NowPlaying => this
                        .now_playing
                        .read(cx)
                        .visible_episode_anchor(ev.id, ev.episode),
                    _ => None,
                };
                if let Some((of, at)) = anchor {
                    this.open_releases_mode(of, at, ev.play_on_pick, window, cx);
                } else if ev.play_on_pick {
                    let s = this.state.read(cx);
                    let anime = s.anime(ev.id).cloned();
                    let label = match ev.last {
                        Some(last) => format!("Ep {}\u{2013}{last}", ev.episode).into(),
                        None => format!("Ep {}", ev.episode).into(),
                    };
                    let of = crate::pages::releases::EpisodeRef {
                        id: ev.id,
                        n: ev.episode,
                        last: ev.last,
                        label,
                        aired: true,
                        follows: anime.is_some() && s.row(ev.id).is_some(),
                    };
                    let vp = window.viewport_size();
                    let at = gpui::Bounds::new(
                        gpui::point((vp.width - px(400.0)) / 2.0, px(110.0)),
                        gpui::Size::default(),
                    );
                    this.open_releases_mode(of, at, true, window, cx);
                }
            },
        )
        .detach();
        cx.subscribe_in(
            &state,
            window,
            |this, _, ev: &crate::episode_downloads::StreamNeedsProvider, _, cx| {
                this.site_pick = Some(*ev);
                cx.notify();
            },
        )
        .detach();
        let scroll = ScrollHandle::new();
        let history =
            cx.new(|cx| crate::pages::history::HistoryPage::new(state.clone(), scroll.clone(), cx));
        cx.subscribe(&history, |this, _, ev, cx| this.on_history_event(ev, cx))
            .detach();
        let statistics = cx.new(|cx| {
            crate::pages::statistics::StatisticsPage::new(state.clone(), scroll.clone(), cx)
        });
        cx.subscribe(&statistics, |this, _, ev, cx| {
            this.on_statistics_event(ev, cx)
        })
        .detach();
        let settings = {
            let (state, scroll) = (state.clone(), scroll.clone());
            cx.new(|cx| crate::pages::settings::SettingsView::new(state, scroll, window, cx))
        };
        cx.subscribe(&settings, |this, _, ev, cx| this.on_settings_event(ev, cx))
            .detach();
        let schedule = {
            let (state, search, scroll) = (state.clone(), search.clone(), scroll.clone());
            cx.new(|cx| crate::pages::schedule::SchedulePage::new(state, search, scroll, cx))
        };
        cx.subscribe_in(&schedule, window, |this, _, ev, window, cx| {
            this.on_schedule_event(ev, window, cx)
        })
        .detach();
        let anime = {
            let (state, scroll) = (state.clone(), scroll.clone());
            cx.new(|cx| crate::pages::anime::AnimePage::new(state, scroll, window, cx))
        };
        cx.subscribe_in(&anime, window, |this, _, ev, window, cx| {
            this.on_anime_page_event(ev, window, cx)
        })
        .detach();
        let now_playing = cx.new(|cx| {
            crate::pages::now_playing::NowPlayingPage::new(state.clone(), scroll.clone(), cx)
        });
        cx.subscribe_in(&now_playing, window, |this, _, ev, window, cx| {
            this.on_now_playing_event(ev, window, cx)
        })
        .detach();
        let player = cx.new(|cx| crate::pages::player::PlayerPage::new(state.clone(), cx));
        let collections = {
            let (state, search) = (state.clone(), search.clone());
            cx.new(|cx| crate::pages::CollectionPage::new(state, search, window, cx))
        };
        cx.subscribe_in(&collections, window, |this, _, ev, window, cx| {
            this.on_collection_event(ev.clone(), window, cx)
        })
        .detach();
        let home =
            cx.new(|cx| crate::pages::home::HomePage::new(state.clone(), scroll.clone(), cx));
        cx.subscribe_in(&home, window, |this, _, ev, window, cx| {
            this.on_home_event(ev, window, cx)
        })
        .detach();
        Self {
            state,
            focus,
            sidebar_width: Animated::new(if collapsed { 0.0 } else { sidebar_full }, RESIZE),
            list_height: Animated::new(list_target(expanded), COLLAPSE),
            last_page: None,
            scroll,
            page_epoch: 0,
            page_scroll: HashMap::new(),
            list_scroll: HashMap::new(),
            search,
            titlebar_should_move: false,
            select_open: None,
            dates: Default::default(),
            filter: SharedString::default(),
            selected: None,
            menu: None,
            releases: None,
            site_pick: None,
            confirm: None,
            menu_fx: Default::default(),
            confirm_fx: Default::default(),
            setup: Default::default(),
            setup_fx: Default::default(),
            pages: crate::pages::PageState::new(window, cx),
            torrents,
            history,
            statistics,
            settings,
            schedule,
            anime,
            now_playing,
            player,
            theater_anim: Animated::new(0.0, THEATER_MOTION),
            last_theater: false,
            collections,
            home,
            sidebar_body: None,
            sidebar_list_height: 0.0,
            sidebar_rail: false,
            sidebar_drag: None,
            sidebar_sel: None,
            sidebar_measure: Default::default(),
            swipe: None,
            page_texts: Default::default(),
            message_timer: false,
            geometry_generation: 0,
            first_frame: true,
            palette: None,
            glow: Default::default(),
        }
    }

    fn intercept_key(
        &mut self,
        keystroke: &gpui::Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.record_shortcut_key(keystroke, cx) || self.palette_key(keystroke, window, cx) {
            return true;
        }
        // #413: Q stops built-in playback on every page (including docked Now Playing and mini
        // player bar), unless theater owns keys or a text input is focused.
        let (builtin_active, in_theater) = {
            let s = self.state.read(cx);
            (
                s.builtin.active,
                s.page() == Page::NowPlaying && s.builtin.theater,
            )
        };
        if keystroke.key == "q"
            && !keystroke.modifiers.control
            && !keystroke.modifiers.alt
            && !keystroke.modifiers.platform
            && !keystroke.modifiers.shift
            && builtin_active
            && !in_theater
            && !self.search.read(cx).focus_handle(cx).is_focused(window)
            && self.focus.is_focused(window)
        {
            self.state.update(cx, |s, cx| s.stop_builtin_player(cx));
            return true;
        }
        false
    }

    /// Outside-press handler for a floated select: closes whichever is open.
    pub(crate) fn dismiss_select(
        cx: &mut Context<Self>,
    ) -> impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static {
        cx.listener(|this, _, _, cx| {
            this.select_open = None;
            cx.notify();
        })
    }

    /// Requests from a page entity (#126).
    fn on_page_event(&mut self, ev: crate::pages::torrents::PageEvent, cx: &mut Context<Self>) {
        use crate::pages::torrents::PageEvent;
        match ev {
            PageEvent::OpenTorrentSettings => self.open_torrent_settings(cx),
            PageEvent::OpenDetails(id) => self.open_details(id, cx),
            PageEvent::WantAnime(ids) => self.want_anime(ids, cx),
        }
        cx.notify();
    }

    /// Give the shell keyboard focus so its actions and shortcuts dispatch.
    pub fn focus(&self, window: &mut Window, cx: &mut gpui::App) {
        window.focus(&self.focus, cx);
    }
}

/// A piece of the Shell's chrome drawn as its own cached view (#126). It draws with the
/// Shell's state and listeners (`draw`), and draws again only when the Shell is notified (which
/// covers `AppState`, which the Shell observes) or for a hover inside it. A page entity's
/// redraws, such as the Torrents countdown, mark the Shell for drawing but do not notify it,
/// so they leave the slot as it was.
///
/// Only the sidebar uses one. The titlebar cannot: gpui does not carry window-control areas
/// (the Windows drag strip and caption buttons) over when a cached view reuses its paint.
pub(crate) struct ChromeSlot {
    shell: gpui::WeakEntity<Shell>,
    draw: fn(&mut Shell, &mut Window, &mut Context<Shell>) -> gpui::AnyElement,
}

impl ChromeSlot {
    fn new(
        shell: &Entity<Shell>,
        draw: fn(&mut Shell, &mut Window, &mut Context<Shell>) -> gpui::AnyElement,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(shell, |_, _, cx| cx.notify()).detach();
        Self {
            shell: shell.downgrade(),
            draw,
        }
    }
}

impl Render for ChromeSlot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Drawn after `Shell::render` returned, so the Shell is free to update here.
        let draw = self.draw;
        self.shell
            .update(cx, |shell, cx| draw(shell, window, cx))
            .unwrap_or_else(|_| div().into_any_element())
    }
}

impl Shell {
    /// Whether the window is narrow enough for the icon rail (UX.md N3).
    pub(crate) fn narrow_window(window: &Window) -> bool {
        window.viewport_size().width < px(layout::RAIL_BELOW_WIDTH)
    }

    /// The sidebar's width at rest: 0 collapsed, the rail on a narrow window, else the
    /// width the user gave it.
    pub(crate) fn sidebar_rest_width(&self, window: &Window, cx: &gpui::App) -> f32 {
        Self::sidebar_width_at_rest(self.state.read(cx), window)
    }

    /// [`Self::sidebar_rest_width`] for the page entities, which have no Shell at hand.
    pub(crate) fn sidebar_width_at_rest(s: &AppState, window: &Window) -> f32 {
        if s.sidebar_collapsed {
            0.0
        } else if Self::narrow_window(window) {
            layout::RAIL_WIDTH
        } else {
            s.sidebar_width
        }
    }

    /// The resize handle on the sidebar's right edge (G4): drag to resize, past the snap
    /// point to close; double-click for the default width.
    fn sidebar_handle(&self, x: f32, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let line = theme.border_strong;
        div()
            .id("sidebar-resize")
            .absolute()
            .top(px(layout::TITLEBAR_HEIGHT))
            .bottom_0()
            .left(px(x - 3.0))
            .w(px(6.0))
            .cursor(gpui::CursorStyle::ResizeLeftRight)
            .child(
                div()
                    .mx_auto()
                    .w(px(2.0))
                    .h_full()
                    .rounded_full()
                    .when(self.sidebar_drag.is_some(), |el| el.bg(line))
                    .hover(move |s| s.bg(line)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                    if ev.click_count >= 2 {
                        this.sidebar_drag = None;
                        this.state.update(cx, |s, cx| {
                            s.set_sidebar_width(layout::SIDEBAR_WIDTH, true, cx)
                        });
                        return;
                    }
                    let w = this.state.read(cx).sidebar_width;
                    this.sidebar_drag = Some((f32::from(ev.position.x), w));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    /// While resizing: a cover that follows the pointer anywhere in the window.
    fn sidebar_drag_cover(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        self.sidebar_drag?;
        Some(
            div()
                .id("sidebar-drag")
                .absolute()
                .inset_0()
                .occlude()
                .cursor(gpui::CursorStyle::ResizeLeftRight)
                .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                    let Some((x0, w0)) = this.sidebar_drag else {
                        return;
                    };
                    let w = w0 + f32::from(ev.position.x) - x0;
                    let reduced = cx.reduce_motion();
                    if w < layout::SIDEBAR_SNAP_CLOSED {
                        // Past the snap point the sidebar shows it will close.
                        this.sidebar_width.set_target(0.0, reduced);
                    } else {
                        let w = crate::state::clamp_sidebar_width(w);
                        this.sidebar_width = Animated::new(w, RESIZE);
                        this.state
                            .update(cx, |s, cx| s.set_sidebar_width(w, false, cx));
                    }
                    cx.notify();
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, ev: &gpui::MouseUpEvent, _, cx| {
                        let Some((x0, w0)) = this.sidebar_drag.take() else {
                            return;
                        };
                        let w = w0 + f32::from(ev.position.x) - x0;
                        this.state.update(cx, |s, cx| {
                            if w < layout::SIDEBAR_SNAP_CLOSED {
                                // Closing keeps the old width for when it opens again.
                                s.set_sidebar_width(w0, true, cx);
                                s.set_sidebar_collapsed(true, cx);
                            } else {
                                s.set_sidebar_width(w, true, cx);
                            }
                        });
                        cx.notify();
                    }),
                )
                .into_any_element(),
        )
    }

    /// One-time torrent site picker when playing an undownloaded episode with no site set (#400).
    fn render_site_picker(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let pending = self.site_pick?;
        let theme = Theme::of(cx).clone();
        let sources: Vec<(String, String)> = self
            .state
            .read(cx)
            .torrent
            .sources
            .iter()
            .filter(|s| {
                seiton_torrent::search::provider_settings(&s.id, s.search_url.is_some()).can_search
            })
            .map(|s| (s.id.clone(), s.name.clone()))
            .collect();
        let mut card = seiton_ui::menu::popover_card(&theme)
            .w(px(320.0))
            .p(px(layout::SPACE_LG))
            .gap(px(layout::SPACE_SM))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child("Torrent site"),
            );
        if sources.is_empty() {
            card = card.child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child("No torrent sites"),
            );
        } else {
            for (ix, (source_id, name)) in sources.into_iter().enumerate() {
                card = card.child(
                    seiton_ui::button::btn_ghost(&theme, name)
                        .id(("site-pick", ix))
                        .w_full()
                        .justify_start()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.site_pick = None;
                            let id = source_id.clone();
                            this.state.update(cx, |s, cx| {
                                s.update_torrent_settings(|t| t.discovery.search_source_id = id);
                                s.stream_undownloaded_episode(
                                    pending.id,
                                    pending.episode,
                                    pending.start,
                                    cx,
                                );
                            });
                            cx.notify();
                        })),
                );
            }
        }
        let vp = window.viewport_size();
        Some(
            gpui::deferred(
                div()
                    .id("site-pick-scrim")
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .occlude()
                    .bg(gpui::black().opacity(0.45))
                    .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                        this.site_pick = None;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .max_w(vp.width - px(layout::SPACE_XL))
                            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                            .child(seiton_ui::frost::frosted(layout::CARD_RADIUS, card)),
                    ),
            )
            .priority(2)
            .into_any_element(),
        )
    }

    /// Toasts (UX.md 4.2): drop the ones that faded out, redraw when the next one is due
    /// to leave, and keep frames coming while one fades.
    fn tick_toasts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next_due = self.state.update(cx, |s, _| {
            s.prune_toasts();
            s.toasts
                .iter()
                .filter(|t| Some(t.id) != s.toast_hovered)
                .map(|t| t.left())
                .reduce(f32::min)
        });
        match next_due {
            Some(left) if left <= 0.0 => window.request_animation_frame(),
            Some(left) if !self.message_timer => {
                self.message_timer = true;
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs_f32(left + 0.02))
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.message_timer = false;
                        cx.notify();
                    });
                })
                .detach();
            }
            _ => {}
        }
    }

    /// Drives the sidebar's tweens from state and keeps frames coming while any is moving.
    /// Returns the sidebar's width for this frame.
    fn tick_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> f32 {
        let reduced = cx.reduce_motion();
        let (collapsed, expanded, page) = {
            let s = self.state.read(cx);
            (s.sidebar_collapsed, s.list_expanded, s.page())
        };
        let rest = self.sidebar_rest_width(window, cx);
        self.sidebar_rail = !collapsed && Self::narrow_window(window);
        if self.sidebar_drag.is_none() {
            self.sidebar_width.set_target(rest, reduced);
        }
        // A folded list opens while an anime is dragged, for its statuses (NAV-13).
        let expanded = expanded || self.state.read(cx).dragging(window, cx);
        self.list_height.set_target(list_target(expanded), reduced);
        let (sidebar_w, sidebar_moving) = self.sidebar_width.value(reduced);
        let (list_h, list_moving) = self.list_height.value(reduced);
        let sel_moving = self.tick_sidebar_selection(page, list_h, reduced);
        if sidebar_moving || list_moving || sel_moving {
            window.request_animation_frame();
        }
        self.sidebar_list_height = list_h;
        sidebar_w
    }

    /// The sidebar body as a cached view (#126), made on the first render.
    fn sidebar_body_view(&mut self, cx: &mut Context<Self>) -> Entity<ChromeSlot> {
        self.sidebar_body
            .get_or_insert_with(|| {
                let shell = cx.entity();
                cx.new(|cx| {
                    ChromeSlot::new(
                        &shell,
                        |shell, window, cx| {
                            if shell.sidebar_rail {
                                shell.render_sidebar_rail(cx)
                            } else {
                                shell.render_sidebar_body(shell.sidebar_list_height, window, cx)
                            }
                        },
                        cx,
                    )
                })
            })
            .clone()
    }

    /// Another page than in the last render: remember where the old one was scrolled, restore
    /// the new one, close what was open and run the page's load hook.
    fn enter_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let prev = self.last_page.replace(page);
        self.page_epoch += 1;
        seiton_ui::scroll::stop_glides(cx);
        if let Some(prev) = prev {
            self.page_scroll.insert(prev, self.scroll.offset());
            if let Some(top) = self.collection_scroll_top(prev, cx) {
                self.list_scroll.insert(prev, top);
            }
        }
        let restore = self.state.read(cx).nav_restore;
        let offset = restore
            .then(|| self.page_scroll.get(&page).copied())
            .flatten()
            .unwrap_or_else(|| point(px(0.0), px(0.0)));
        self.scroll.set_offset(offset);
        let list_restore = restore
            .then(|| self.list_scroll.get(&page).map(|o| (page, *o)))
            .flatten();
        self.collections
            .update(cx, |p, _| p.list_restore = list_restore);
        self.select_open = None;
        self.dates.close();
        self.menu = None;
        self.swap_search_text(prev, page, window, cx);
        self.on_page_changed(page, window, cx);
    }

    /// The animated sidebar, `width` wide this frame, over its part of the glow.
    fn render_sidebar(
        &self,
        width: f32,
        bleed: Option<AnyElement>,
        body: Entity<ChromeSlot>,
        cx: &gpui::App,
    ) -> gpui::Div {
        div()
            .relative()
            .tab_index(1)
            .tab_stop(false)
            .tab_group()
            .h_full()
            .flex_none()
            .overflow_hidden()
            .w(px(width))
            .pt(px(layout::TITLEBAR_HEIGHT))
            .when(width > 0.0, |el| el.children(bleed))
            // Not drawn while fully collapsed, so Tab skips its hidden rows (#14).
            .when(width > 0.0, |el| {
                el.child(
                    body.cached(
                        gpui::StyleRefinement::default()
                            .w(px(if self.sidebar_rail {
                                layout::RAIL_WIDTH
                            } else {
                                self.state.read(cx).sidebar_width
                            }))
                            .h_full(),
                    ),
                )
            })
    }

    /// The content card is inset from the window edge and floats over glass; frosted, the
    /// glass shows through it too (#137). The glow lies under the page (UI-27).
    fn render_card(
        &mut self,
        theme: &Theme,
        glow: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.panel())
            .children(glow)
            .child({
                let dir = self.state.read(cx).nav_dir;
                let page = self.render_page(window, cx);
                seiton_ui::motion::page_enter(
                    ElementId::NamedInteger("page-enter".into(), self.page_epoch),
                    div().size_full().child(page),
                    dir,
                )
            })
    }

    /// Right of the sidebar: the content card, the now playing bar and the status strip.
    fn render_main(
        &mut self,
        theme: &Theme,
        glow: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let collapsed = self.state.read(cx).sidebar_collapsed;
        let card = self.render_card(theme, glow, window, cx);
        div()
            .tab_index(2)
            .tab_stop(false)
            .tab_group()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .pt(px(layout::TITLEBAR_HEIGHT))
            .pr(px(8.0))
            .when(collapsed, |el| el.pl(px(8.0)))
            .child(card)
            // The bar slides up into place when playback is recognized (MOTION.md 4.9).
            .children(self.render_now_playing(cx).map(|bar| {
                use gpui::AnimationExt as _;
                div()
                    .child(bar)
                    .with_animation("nowbar-in", seiton_ui::motion::SLOW.animation(), |el, t| {
                        el.relative().opacity(t).top(px(12.0 * (1.0 - t)))
                    })
                    .into_any_element()
            }))
            .child(crate::status::status_strip(theme, self.state.read(cx)))
    }

    /// Actions that work on every page: navigation, search, playback, the palette and Esc.
    fn with_app_actions(el: Stateful<gpui::Div>, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        el.on_action(cx.listener(|this, _: &GoBack, _, cx| {
            this.state.update(cx, |s, cx| s.go_back(cx));
        }))
        .on_action(cx.listener(|this, _: &GoForward, _, cx| {
            this.state.update(cx, |s, cx| s.go_forward(cx));
        }))
        .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
            this.state.update(cx, |s, cx| s.toggle_sidebar(cx));
        }))
        .on_action(cx.listener(|this, _: &OpenSearch, window, cx| {
            this.open_search(window, cx);
        }))
        .on_action(cx.listener(|this, _: &Synchronize, _, cx| {
            this.state.read(cx).services.sync.synchronize();
        }))
        .on_action(cx.listener(|this, _: &PlayNext, _, cx| {
            if let Some(id) = this.page_selected(cx) {
                this.state.update(cx, |s, cx| s.play_next(id, cx));
            }
        }))
        .on_action(cx.listener(|this, _: &PlayRandom, _, cx| {
            this.state.update(cx, |s, cx| s.play_random_anime(cx));
        }))
        // LIBR-06: moved here from the context menu's Play submenu (#303).
        .on_action(cx.listener(|this, _: &PlayLastWatched, _, cx| {
            this.state
                .update(cx, |s, cx| s.play_next_of_last_watched(cx));
        }))
        .on_action(cx.listener(|this, _: &RenameFile, window, cx| {
            this.rename_selected_file(window, cx);
        }))
        .on_action(cx.listener(|this, _: &Refresh, _, cx| this.refresh_page(cx)))
        .on_action(cx.listener(|this, _: &ToggleCommandPalette, window, cx| {
            this.toggle_palette(window, cx);
        }))
        .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
            this.state
                .update(cx, |s, cx| s.navigate(Page::Settings, cx));
        }))
        .on_action(
            cx.listener(|this, _: &ClearSearch, window, cx| this.on_clear_search(window, cx)),
        )
    }

    /// Esc: closes the topmost open thing, else clears the selection, leaves the anime page
    /// or clears the search box.
    fn on_clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cx.stop_active_drag(window)
            || self.menu.take().is_some()
            || self.releases.take().is_some()
            || self.site_pick.take().is_some()
            || self.anime.update(cx, |a, cx| a.close_on_escape(cx))
            || self.pages.browser.file_menu.take().is_some()
            || self.close_setup_helper()
            || self.dates.close()
            || self.schedule.update(cx, |p, cx| p.close_dates(cx))
            || self.close_overlay_on_escape(cx)
        {
            cx.notify();
            return;
        }
        // Esc closes the Find torrents drawer; an open select inside it goes first.
        if self.torrents.update(cx, |t, cx| t.close_find_on_escape(cx)) {
            cx.notify();
            return;
        }
        // SRCH-02: Esc on an open filter menu only closes it. Clearing stays on the
        // pill's x, so Esc never wipes several genre or tag picks (#238).
        if self.select_open.take().is_some()
            || self.history.update(cx, |p, cx| p.close_select(cx))
            || self.close_settings_select(cx)
            || self.schedule.update(cx, |p, cx| p.close_select(cx))
            || self.collections.update(cx, |p, cx| p.close_select(cx))
        {
            cx.notify();
            return;
        }
        // #104: Esc clears the selection before the search box.
        if self.clear_selection(cx) {
            return;
        }
        // Esc on the built-in player: close tracks menu -> exit full screen -> stop & return (#408).
        let (page, theater, builtin_active) = {
            let s = self.state.read(cx);
            (s.page(), s.builtin.theater, s.builtin.active)
        };
        if page == Page::NowPlaying && theater {
            if self.player.update(cx, |p, cx| p.handle_escape(window, cx)) {
                return;
            }
        } else if page == Page::NowPlaying && builtin_active {
            // #413: Esc while docked in Now Playing shrinks to the bottom mini player bar.
            self.state.update(cx, |s, cx| s.leave_now_playing(cx));
            return;
        }
        // Esc leaves the anime page for where it was opened from (issue #2).
        if matches!(self.state.read(cx).page(), Page::Anime(_))
            && self.search.read(cx).value().is_empty()
        {
            self.state.update(cx, |s, cx| s.go_back(cx));
            return;
        }
        self.clear_search_box(window, cx);
    }

    /// Actions on the focused or selected entries.
    fn with_list_actions(el: Stateful<gpui::Div>, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        el.on_action(cx.listener(|this, _: &IncrementEpisode, _, cx| this.step_selected(1, cx)))
            .on_action(cx.listener(|this, _: &DecrementEpisode, _, cx| this.step_selected(-1, cx)))
            .on_action(cx.listener(|this, _: &OpenDetails, _, cx| {
                if let Some(id) = this.page_selected(cx) {
                    this.open_details(id, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &RemoveSelected, _, cx| {
                let ids = this.selected_ids(cx);
                this.remove_entries(ids, cx);
            }))
            // LIST-09: Ctrl+O opens the focused entry's folder.
            .on_action(cx.listener(|this, _: &OpenFolder, _, cx| {
                if let Some(id) = this.page_selected(cx) {
                    this.state.update(cx, |s, cx| s.open_folder(id, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &CopyTitle, _, cx| this.copy_selection(cx)))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| this.select_all(cx)))
            .on_action(cx.listener(|this, _: &Score0, _, cx| this.score_selected(0, cx)))
            .on_action(cx.listener(|this, _: &Score1, _, cx| this.score_selected(1, cx)))
            .on_action(cx.listener(|this, _: &Score2, _, cx| this.score_selected(2, cx)))
            .on_action(cx.listener(|this, _: &Score3, _, cx| this.score_selected(3, cx)))
            .on_action(cx.listener(|this, _: &Score4, _, cx| this.score_selected(4, cx)))
            .on_action(cx.listener(|this, _: &Score5, _, cx| this.score_selected(5, cx)))
            .on_action(cx.listener(|this, _: &Score6, _, cx| this.score_selected(6, cx)))
            .on_action(cx.listener(|this, _: &Score7, _, cx| this.score_selected(7, cx)))
            .on_action(cx.listener(|this, _: &Score8, _, cx| this.score_selected(8, cx)))
            .on_action(cx.listener(|this, _: &Score9, _, cx| this.score_selected(9, cx)))
    }

    /// Keyboard focus: Tab, the arrow keys, extending the selection and the item menu.
    fn with_focus_actions(el: Stateful<gpui::Div>, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        el.on_action(|_: &FocusNext, window, cx| seiton_ui::focus::tab(true, window, cx))
            .on_action(|_: &FocusPrev, window, cx| seiton_ui::focus::tab(false, window, cx))
            .on_action(cx.listener(|this, _: &FocusUp, _, cx| this.arrow_key(Step::Up, cx)))
            .on_action(cx.listener(|this, _: &FocusDown, _, cx| this.arrow_key(Step::Down, cx)))
            .on_action(cx.listener(|this, _: &FocusLeft, _, cx| this.arrow_key(Step::Left, cx)))
            .on_action(cx.listener(|this, _: &FocusRight, _, cx| this.arrow_key(Step::Right, cx)))
            .on_action(cx.listener(|this, _: &ExtendUp, _, cx| this.step_focus(Step::Up, true, cx)))
            .on_action(
                cx.listener(|this, _: &ExtendDown, _, cx| this.step_focus(Step::Down, true, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ExtendLeft, _, cx| this.step_focus(Step::Left, true, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ExtendRight, _, cx| this.step_focus(Step::Right, true, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleSelected, _, cx| this.toggle_focus(cx)))
            .on_action(
                cx.listener(|this, _: &OpenItemMenu, window, cx| this.focus_menu(window, cx)),
            )
    }
}

fn list_target(expanded: bool) -> f32 {
    if expanded { LIST_CHILDREN_HEIGHT } else { 0.0 }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        // UI-18: the base size is the window's rem size; every `ui_size` follows it.
        let typography = Typography::of(cx);
        window.set_rem_size(px(typography.base_size));
        if std::mem::take(&mut self.first_frame) {
            window.on_next_frame(|_, _| crate::startup_mark("first frame"));
        }
        let frame = Frame::resolve(window);
        // Edited numbers fade their accent out (MOTION.md 4.7).
        if self.state.read(cx).flashing() {
            window.request_animation_frame();
        }
        // Posters are decoded at the display's pixel density; re-decode when it changes.
        let scale = window.scale_factor();
        self.state.update(cx, |s, cx| {
            if s.posters.set_scale(scale, cx) {
                cx.notify();
            }
        });

        self.tick_toasts(window, cx);
        self.tick_anime_drag(cx);
        if self.state.read(cx).page() == Page::NowPlaying && !self.state.read(cx).has_now_page() {
            self.state.update(cx, |s, cx| s.leave_empty_now_playing(cx));
        }
        let sidebar_w = self.tick_sidebar(window, cx);
        let sidebar_body = self.sidebar_body_view(cx);
        let page = self.state.read(cx).page();
        let page_changed = Some(page) != self.last_page;
        if page_changed {
            self.enter_page(page, window, cx);
        }

        // Unified Now Playing theater <-> carousel card transition (#408, #414).
        let reduced = cx.reduce_motion();
        let theater_want = {
            let s = self.state.read(cx);
            page == Page::NowPlaying
                && (s.builtin.active || s.builtin.pending_stream.is_some())
                && s.builtin.theater
        };
        if page != Page::NowPlaying {
            self.theater_anim = Animated::new(0.0, THEATER_MOTION);
            self.last_theater = false;
        } else if page_changed && theater_want {
            // Opening straight into full-window playback from another page snaps directly to
            // theater; docking to the carousel (ending or back arrow) animates smoothly 1.0 -> 0.0.
            self.theater_anim = Animated::new(1.0, THEATER_MOTION);
            self.last_theater = true;
            self.player.update(cx, |p, cx| p.opened(window, cx));
        } else {
            if theater_want != self.last_theater {
                self.last_theater = theater_want;
                if theater_want {
                    self.player.update(cx, |p, cx| p.opened(window, cx));
                } else {
                    self.focus(window, cx);
                }
            }
            self.theater_anim
                .set_target(if theater_want { 1.0 } else { 0.0 }, reduced);
        }
        let (theater_t, theater_moving) = self.theater_anim.value(reduced);
        if theater_moving {
            window.request_animation_frame();
        }
        let animating_theater = page == Page::NowPlaying && theater_t > 0.001 && theater_t < 0.999;
        self.now_playing
            .update(cx, |p, cx| p.set_hide_center_video(animating_theater, cx));

        // Fully expanded theater inside Page::NowPlaying.
        if page == Page::NowPlaying && theater_t >= 0.999 {
            return div()
                .id("shell-root")
                .key_context(SHELL_CONTEXT)
                .track_focus(&self.focus)
                .relative()
                .size_full()
                .bg(gpui::black())
                .text_color(theme.text)
                .font_family(typography.family.clone())
                .text_size(ui_size(layout::TEXT_BODY))
                .when(
                    !window.is_fullscreen() && frame.corner_radius() > 0.0,
                    |el| el.rounded(px(frame.corner_radius())).overflow_hidden(),
                )
                .map(|el| Self::with_app_actions(el, cx))
                .child(self.player.clone())
                .children(self.releases.clone())
                .children(self.render_site_picker(window, cx))
                .children(self.render_palette(window, cx))
                .children(self.render_toasts(window, cx))
                .children(
                    (!window.is_fullscreen())
                        .then(|| Self::render_resize_borders(frame))
                        .into_iter()
                        .flatten(),
                )
                .into_any_element();
        }

        // Morphing video overlay while animating between full-window theater and Now Playing's
        // center carousel card.
        let theater_morph = animating_theater.then(|| {
            let vp = window.viewport_size();
            let measured = self.now_playing.read(cx).center_card_bounds();
            let card = if measured.size.width > px(1.0) && measured.size.height > px(1.0) {
                measured
            } else {
                let panel_w = (f32::from(vp.width) - sidebar_w).max(320.0);
                let cw = (panel_w * 0.48).clamp(320.0, 560.0);
                let ch = cw * seiton_ui::episode::ART_ASPECT;
                gpui::Bounds::new(
                    point(
                        px(sidebar_w + (panel_w - cw) * 0.5),
                        px((f32::from(vp.height) - ch) * 0.44),
                    ),
                    gpui::size(px(cw), px(ch)),
                )
            };
            let lerp = |a: f32, b: f32| a + (b - a) * theater_t;
            let x = lerp(f32::from(card.origin.x), 0.0);
            let y = lerp(f32::from(card.origin.y), 0.0);
            let w = lerp(f32::from(card.size.width), f32::from(vp.width));
            let h = lerp(f32::from(card.size.height), f32::from(vp.height));
            let r = lerp(
                seiton_ui::episode::ART_RADIUS,
                if window.is_fullscreen() {
                    0.0
                } else {
                    frame.corner_radius()
                },
            );
            let (vframe, vdims) = {
                let s = self.state.read(cx);
                (s.builtin.surface.frame(), s.builtin.surface.dims())
            };
            div()
                .id("theater-morph")
                .absolute()
                .inset_0()
                .occlude()
                .bg(gpui::black().opacity(theater_t * 0.92))
                .child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(w))
                        .h(px(h))
                        .rounded(px(r))
                        .bg(gpui::black())
                        .child(seiton_ui::video::video_view(vframe, vdims, r, |_, _| {})),
                )
        });

        // The glow carries the corners of what it fills (see `seiton_ui::clip`).
        let card_round =
            gpui::Corners::all(px(seiton_ui::clip::inner_radius(layout::PANEL_RADIUS, 1.0)));
        let glow = self.glow.layer(&theme, &self.state, card_round, window, cx);
        let window_r = px(frame.corner_radius());
        let sidebar_bleed = self.glow.sidebar_layer(gpui::Corners {
            top_left: window_r,
            bottom_left: window_r,
            ..Default::default()
        });
        // Tab order (#14): titlebar, then sidebar, then the page; menus and dialogs keep
        // Tab inside themselves.
        let sidebar = self.render_sidebar(sidebar_w, sidebar_bleed, sidebar_body, cx);
        let handle = (!self.sidebar_rail && sidebar_w > 0.0)
            .then(|| self.sidebar_handle(sidebar_w, &theme, cx));
        let main = self.render_main(&theme, glow, window, cx);

        div()
            .id("shell-root")
            .key_context(SHELL_CONTEXT)
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .bg(theme.glass())
            .text_color(theme.text)
            .font_family(typography.family.clone())
            .text_size(ui_size(layout::TEXT_BODY))
            .when(frame.corner_radius() > 0.0, |el| {
                el.rounded(px(frame.corner_radius())).overflow_hidden()
            })
            .on_scroll_wheel(cx.listener(|this, ev, window, cx| {
                this.on_swipe_wheel(ev, window, cx);
            }))
            .map(|el| Self::with_app_actions(el, cx))
            .map(|el| Self::with_nav_shortcuts(el, cx))
            .map(|el| Self::with_menu_actions(el, cx))
            .map(|el| Self::with_list_actions(el, cx))
            .map(|el| Self::with_focus_actions(el, cx))
            // Mouse back/forward buttons (XBUTTON1/2).
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, _, cx| this.state.update(cx, |s, cx| s.go_back(cx))),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, _, cx| this.state.update(cx, |s, cx| s.go_forward(cx))),
            )
            .child(sidebar)
            .child(main)
            .children(handle)
            .child(self.render_titlebar(frame, window, cx))
            .children(self.render_drop_shelf(&theme, sidebar_w, window, cx))
            .children(self.render_menu(window, cx))
            .children(self.releases.clone())
            .children(self.render_site_picker(window, cx))
            .children(self.render_dialog(window, cx))
            .children(
                self.torrents
                    .update(cx, |t, cx| t.render_torrent_overlays(window, cx)),
            )
            .children(self.render_palette(window, cx))
            .children(self.render_setup_helper(window, cx))
            .children(self.render_toasts(window, cx))
            .children(theater_morph)
            .children(self.render_swipe(&theme, cx))
            .children(Self::render_resize_borders(frame))
            .children(self.sidebar_drag_cover(cx))
            .into_any_element()
    }
}
