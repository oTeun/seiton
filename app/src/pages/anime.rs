//! Anime page (issue #2, MEDIA-09/10/11; layout #58): a banner hero with the title, actions and
//! the list panel, then the synopsis and episode list beside the details, related anime and
//! recognition settings. A page of the main window with back/forward history.
//! Opening refreshes the anime from AniList when online (at most every few minutes; F5
//! always does); offline the cached data is shown.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    MouseButton, MouseDownEvent, ObjectFit, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, img,
    linear_color_stop, linear_gradient, prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_core::format::{
    airing_status_name, format_date_range, format_duration_minutes, format_name, format_number,
    format_relative_time, format_season,
};
use seiton_core::{Anime, AnimeId, AnimeUserSettings, ListGroup, ListStatus, Titles};
use seiton_mapping::AnimeMapping;
use seiton_store::QueueItem;
use seiton_ui::button::{btn_ghost, btn_primary, icon_button};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::text_input;
use seiton_ui::menu::{float, menu_list, popover_card, select_row, select_trigger};
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, ink, layout};
use seiton_ui::typography::ui_size;

use super::{section_title, text_field};
use crate::date_picker::date_field;
use crate::nav::Page;
use crate::shell::{Confirm, ContextMenu, Shell};
use crate::state::AppState;

/// Opening an anime again within this long does not refetch it (F5 still does).
const REFRESH_AFTER: Duration = Duration::from_secs(5 * 60);
/// Anime remembered from search results, relations and refreshes before the oldest go.
const MAX_HINTS: usize = 200;
const POSTER_W: f32 = crate::posters::MAX_POSTER_W;
const BANNER_H: f32 = 250.0;
/// How far the poster reaches up into the banner.
const POSTER_OVERLAP: f32 = 140.0;
/// Width of the list panel and the most the side column grows.
const PANEL_W: f32 = 320.0;
/// Synopses longer than this start collapsed to [`SYNOPSIS_LINES`] lines.
const SYNOPSIS_COLLAPSE_CHARS: usize = 240;
const SYNOPSIS_LINES: usize = 3;
/// Keeps synopsis lines readable on wide windows.
const SYNOPSIS_MAX_W: f32 = 680.0;

/// Editable recognition settings and notes (MEDIA-11).
struct AnimeForm {
    display_title: Entity<InputState>,
    synonyms: Entity<InputState>,
    folder: Entity<InputState>,
    notes: Entity<InputState>,
}

/// State of the anime page that outlives a visit.
pub struct AnimePage {
    /// Anime the form was last filled for; opening another refills it.
    shown: Option<AnimeId>,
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
    /// Long synopsis shown in full.
    synopsis_open: bool,
    /// List panel showing dates, rewatches and notes.
    entry_open: bool,
    /// Recognition settings unfolded.
    recognition_open: bool,
}

impl AnimePage {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        Self {
            shown: None,
            form: AnimeForm {
                display_title: text_field(window, cx, "Use the AniList title"),
                synonyms: text_field(window, cx, "Other names, separated by ;"),
                folder: text_field(window, cx, "Folder with the episodes"),
                notes: text_field(window, cx, "Notes"),
            },
            hints: HashMap::new(),
            links: HashMap::new(),
            refreshed: HashMap::new(),
            refreshing: None,
            mapping: None,
            episode_page: None,
            synopsis_open: false,
            entry_open: false,
            recognition_open: false,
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
}

impl Shell {
    /// Show the anime page for `id` (list rows, cards, search, schedule, now playing...).
    pub(crate) fn open_details(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        self.menu = None;
        let hint = self
            .pages
            .search
            .anime(id)
            .or_else(|| self.pages.seasons.anime(id));
        if let Some(a) = hint {
            self.pages.anime.hint(a);
        }
        self.state
            .update(cx, |s, cx| s.navigate(Page::Anime(id), cx));
        cx.notify();
    }

    /// The anime: list row first (freshest), then what the page has seen.
    fn page_anime(&self, id: AnimeId, cx: &Context<Self>) -> Option<Anime> {
        self.state
            .read(cx)
            .row(id)
            .map(|r| r.anime.clone())
            .or_else(|| self.pages.anime.anime(id))
    }

    pub(super) fn anime_page_opened(
        &mut self,
        id: AnimeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pages.anime.shown != Some(id) {
            self.pages.anime.shown = Some(id);
            self.pages.anime.episode_page = None;
            self.pages.anime.synopsis_open = false;
            self.pages.anime.entry_open = false;
            self.pages.anime.recognition_open = false;
            self.fill_anime_form(id, window, cx);
        }
        if self.page_anime(id, cx).is_none() {
            let cached = self
                .state
                .read(cx)
                .services
                .store
                .get_anime(id)
                .ok()
                .flatten();
            if let Some(a) = cached {
                self.pages.anime.hint(a);
            }
        }
        let fresh = self
            .pages
            .anime
            .refreshed
            .get(&id)
            .is_some_and(|t| t.elapsed() < REFRESH_AFTER);
        if !fresh {
            self.refresh_anime(id, cx);
        }
        self.load_mapping(id, cx);
    }

    fn fill_anime_form(&mut self, id: AnimeId, window: &mut Window, cx: &mut Context<Self>) {
        let (user, notes): (AnimeUserSettings, String) = {
            let s = self.state.read(cx);
            (
                s.user.get(&id).cloned().unwrap_or_default(),
                s.row(id).map(|r| r.entry.notes.clone()).unwrap_or_default(),
            )
        };
        let f = &self.pages.anime.form;
        let set =
            |e: &Entity<InputState>, v: String, window: &mut Window, cx: &mut Context<Self>| {
                e.update(cx, |i, cx| i.set_value(v, window, cx))
            };
        set(&f.display_title, user.display_title, window, cx);
        set(&f.synonyms, user.synonyms.join("; "), window, cx);
        set(&f.folder, user.folder, window, cx);
        set(&f.notes, notes, window, cx);
    }

    /// Refetch the anime from AniList (page open, F5); offline the cache stays.
    pub(super) fn refresh_anime(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        let sync = self.state.read(cx).services.sync.clone();
        self.pages.anime.refreshing = Some(id);
        let task = gpui_tokio::Tokio::spawn(cx, async move { sync.refresh_anime(id).await });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.anime;
                if page.refreshing == Some(id) {
                    page.refreshing = None;
                }
                if let Ok(Ok(d)) = result {
                    page.refreshed.insert(id, Instant::now());
                    page.links.insert(id, d.external_links);
                    this.state
                        .update(cx, |s, cx| s.request_posters(std::iter::once(&d.anime), cx));
                    this.pages.anime.hint(d.anime);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Episode titles and air dates (AniZip): from the cache, fetched when stale and online.
    fn load_mapping(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        if self.pages.anime.mapping_for(id).is_some() {
            return;
        }
        let sync = self.state.read(cx).services.sync.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move { sync.mapping(id).await });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(m))) = task.await {
                let _ = this.update(cx, |this, cx| {
                    if this.pages.anime.shown == Some(id) {
                        this.pages.anime.mapping = Some((id, Arc::new(m)));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// MEDIA-11: display title, recognition synonyms and folder.
    fn save_recognition(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        let f = &self.pages.anime.form;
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
        self.state.update(cx, |s, cx| {
            let settings = AnimeUserSettings {
                display_title,
                synonyms,
                folder,
            };
            match s.services.store.set_anime_user(id, &settings) {
                Ok(()) => {
                    s.reload_list();
                    s.flash("Saved.", false);
                }
                Err(e) => s.flash(format!("Could not save: {e}"), true),
            }
            cx.notify();
        });
    }

    /// MEDIA-10: the entry notes, through the store and the sync queue.
    fn save_notes(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        let notes = self.pages.anime.form.notes.read(cx).value().to_string();
        self.state.update(cx, |s, cx| {
            if s.row(id).is_some_and(|r| r.entry.notes != notes) {
                s.edit_entry(id, |e| e.notes = notes, cx);
            }
            s.flash("Saved.", false);
            cx.notify();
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
    pub(super) fn anime_page(
        &mut self,
        id: AnimeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let Some(anime) = self.page_anime(id, cx) else {
            let body = if self.pages.anime.refreshing == Some(id) {
                super::loading_row(&theme, "anime-loading", "Loading...")
            } else {
                super::empty_state(
                    &theme,
                    Icon::Offline,
                    "Not available offline",
                    "This anime is not cached yet. It loads when you are online (F5).",
                )
            };
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(body)
                .into_any_element();
        };
        let body = div()
            .flex()
            .flex_col()
            .pb(px(24.0))
            .child(self.anime_hero(&theme, &anime, window, cx))
            .child(
                div()
                    .px(px(24.0))
                    .pt(px(20.0))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_start()
                    .gap(px(24.0))
                    .child(
                        div()
                            .flex_grow(2.0)
                            .flex_basis(px(420.0))
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(22.0))
                            .child(self.anime_synopsis(&theme, &anime, cx))
                            .child(self.anime_episodes(&theme, &anime, cx)),
                    )
                    .child(
                        div()
                            .flex_grow(1.0)
                            .flex_basis(px(280.0))
                            .max_w(px(PANEL_W))
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(22.0))
                            .child(self.anime_details(&theme, &anime))
                            .children(anime_scores(&theme, &anime))
                            .children(anime_tags(&theme, &anime))
                            .children(self.anime_links(&theme, &anime, cx))
                            .children(self.anime_relations(&theme, &anime, cx))
                            .child(self.anime_recognition(&theme, id, cx)),
                    ),
            );
        seiton_ui::scroll::scroll_column("anime-scroll", &self.scroll, body).into_any_element()
    }

    /// Banner with the poster, the title block with its actions, and the list panel.
    fn anime_hero(
        &mut self,
        theme: &Theme,
        anime: &Anime,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = anime.id;
        let banner = self.banner_of(anime, cx);
        let source = self.poster_of(anime, cx);
        let state = self.state.read(cx);
        let title = state.title_of(anime);
        let next = state
            .row(id)
            .map(|r| seiton_library::next_episode_number(Some(&r.entry), anime.total_episodes()));
        let mut alt: Vec<String> = alt_titles(&anime.titles, &title);
        alt.dedup();
        let eyebrow = [
            format_name(anime.format).to_string(),
            format_season(&anime.season_info(), ""),
            airing_status_name(anime.status).to_string(),
            anime.studios.first().cloned().unwrap_or_default(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty() && s != "Unknown")
        .collect::<Vec<_>>()
        .join("  ·  ");
        let stats = hero_stats(anime);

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
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .opacity(if anime.banner_url.is_some() { 1.0 } else { 0.6 }),
                )
            })
            // Fade into the page over the whole height, so the header reads on any banner
            // without a hard edge.
            .child(div().absolute().size_full().bg(linear_gradient(
                180.0,
                linear_color_stop(theme.bg.opacity(0.0), 0.0),
                linear_color_stop(theme.bg, 1.0),
            )));

        // Play first; the rest of the anime's actions live in More, the same menu as a right
        // click on the anime anywhere else (MEDIA-01).
        let mut actions = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0));
        // Not on the list, the list panel offers the add buttons instead.
        if let Some(n) = next {
            actions = actions.child(
                btn_primary(theme, format!("Play episode {n}"))
                    .id("anime-play-next")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |s, cx| s.play_next(id, cx));
                    })),
            );
        }
        actions = actions.child(
            action_button(theme, Icon::Cloud, "Find torrents", true)
                .id("anime-torrents")
                .on_click(
                    cx.listener(move |this, _, window, cx| this.open_find_torrents(id, window, cx)),
                ),
        );
        if let Some(url) = anime.trailer_url() {
            actions = actions.child(
                action_button(theme, Icon::Play, "Trailer", false)
                    .id("anime-trailer")
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
            );
        }
        actions = actions
            .child(
                action_button(theme, Icon::Folder, "Folder", false)
                    .id("anime-folder")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |s, cx| s.open_folder(id, cx))
                    })),
            )
            .child(
                action_button(theme, Icon::More, "More", false)
                    .id("anime-more")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.open_menu(
                                ContextMenu {
                                    anime: id,
                                    position: ev.position,
                                },
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    ),
            )
            .child(
                icon_button(theme, Icon::Sync, self.pages.anime.refreshing != Some(id))
                    .id("anime-refresh")
                    .size(px(30.0))
                    .tooltip(text_tooltip("Refresh from AniList (F5)"))
                    .on_click(cx.listener(move |this, _, _, cx| this.refresh_anime(id, cx))),
            );

        let (muted, text) = (theme.text_muted, theme.text);
        let ident = div()
            .flex_grow(1.0)
            .flex_basis(px(320.0))
            .min_w_0()
            .pb(px(4.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .when(!eyebrow.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(muted)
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
                        .text_color(muted)
                        .truncate()
                        .child(alt.join("  /  ")),
                )
            })
            .when(!stats.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_end()
                        .gap(px(18.0))
                        .children(stats.into_iter().map(|(value, label)| {
                            div()
                                .flex()
                                .flex_row()
                                .items_end()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(ui_size(layout::TEXT_TITLE))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(text)
                                        .child(value),
                                )
                                .child(
                                    div()
                                        .pb(px(1.0))
                                        .text_size(ui_size(layout::TEXT_SMALL))
                                        .text_color(muted)
                                        .child(label),
                                )
                        })),
                )
            })
            .when(!anime.genres.is_empty(), |el| {
                el.child(chips(theme, anime.genres.iter().cloned()))
            })
            .child(div().pt(px(4.0)).child(actions));

        let panel = self.anime_entry(theme, anime, window, cx);
        div().flex().flex_col().child(banner_el).child(
            div()
                .relative()
                .px(px(24.0))
                .mt(px(-POSTER_OVERLAP))
                .flex()
                .flex_row()
                .flex_wrap()
                .items_end()
                .gap(px(24.0))
                .child(
                    div()
                        .id("anime-poster")
                        .flex_none()
                        .cursor_pointer()
                        .rounded(px(10.0))
                        .shadow_lg()
                        .child(poster(
                            theme,
                            ("anime-poster-img", id.0 as usize),
                            source,
                            POSTER_W,
                        ))
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&id.anilist_url()))),
                )
                .child(ident)
                .child(panel),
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
        let panel = div()
            .flex_none()
            .w(px(PANEL_W))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(14.0))
            .rounded(px(layout::CARD_RADIUS))
            .border_1()
            .border_color(theme.border_strong)
            .bg(theme.surface_card)
            .shadow_lg();
        let state = self.state.read(cx);
        let Some(row) = state.row(id).cloned() else {
            // Only the common two; the status can be changed right after adding.
            let add = |group: ListGroup, primary: bool, cx: &mut Context<Self>| {
                let anime = anime.clone();
                let label = if primary {
                    format!("Add to {}", group.name())
                } else {
                    group.name().to_string()
                };
                let button = if primary {
                    btn_primary(theme, label)
                } else {
                    btn_ghost(theme, label)
                        .border_1()
                        .border_color(theme.border_strong)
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
            return panel
                .child(section_title(theme, "My list"))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_BODY))
                        .text_color(theme.text_muted)
                        .child("Not on your list yet. Add it, then change the status any time."),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(6.0))
                        .child(add(ListGroup::Watching, true, cx))
                        .child(add(ListGroup::Planning, false, cx)),
                );
        };
        let fmt = state.score_format();
        let queued = state.services.store.queue_item(id).ok().flatten();
        let now = AppState::now();
        let group = row.entry.status.group();
        let status_open = self.select_open == Some("anime-status");
        let score_open = self.select_open == Some("anime-score");
        let toggle = |key: &'static str| {
            move |this: &mut Self, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.select_open = if this.select_open == Some(key) {
                    None
                } else {
                    Some(key)
                };
                cx.notify();
            }
        };
        let status_select = div()
            .relative()
            .flex_1()
            .min_w_0()
            .child(
                select_trigger(theme, group.name(), status_open)
                    .id("anime-status")
                    .on_click(cx.listener(toggle("anime-status"))),
            )
            .when(status_open, |el| {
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
                    34.0,
                    Shell::dismiss_select(cx),
                ))
            });
        let current_score = row.entry.score;
        let score_select = div()
            .relative()
            .flex_none()
            .w(px(96.0))
            .child(
                select_trigger(theme, fmt.format_or(current_score, "-"), score_open)
                    .id("anime-score")
                    .on_click(cx.listener(toggle("anime-score"))),
            )
            .when(score_open, |el| {
                let menu =
                    popover_card(theme)
                        .w(px(96.0))
                        .child(menu_list("anime-score-list").children(
                            fmt.steps().into_iter().map(|(v, l)| {
                                select_row(
                                    theme,
                                    if v == 0 { "-".to_string() } else { l },
                                    v == current_score,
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
                    34.0,
                    Shell::dismiss_select(cx),
                ))
            });

        let total = anime.total_episodes();
        let watched = row.entry.progress;
        let ratio = total
            .filter(|t| *t > 0)
            .map_or(0.0, |t| (watched as f32 / t as f32).min(1.0));
        let progress = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_end()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_PAGE_TITLE + 2.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(watched.to_string()),
                    )
                    .child(
                        div()
                            .pb(px(2.0))
                            .text_size(ui_size(layout::TEXT_BODY))
                            .text_color(theme.text_faint)
                            .child(format!(
                                "/ {}",
                                total.map_or_else(|| "?".to_string(), |t| t.to_string())
                            )),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .h(px(6.0))
                    .rounded(px(3.0))
                    .bg(ink(0.10))
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(ratio))
                            .rounded(px(3.0))
                            .bg(theme.accent),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(2.0))
                    .child(
                        icon_button(theme, Icon::Minus, watched > 0)
                            .id("anime-dec")
                            .size(px(28.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.increment(id, -1, cx))
                            })),
                    )
                    .child(
                        icon_button(theme, Icon::Plus, total.is_none_or(|t| watched < t))
                            .id("anime-inc")
                            .size(px(28.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.increment(id, 1, cx))
                            })),
                    ),
            );

        let (chip, problem) = self.sync_state(theme, id, queued.as_ref(), now, cx);
        let open = self.pages.anime.entry_open;
        let text = theme.text;
        let more_toggle = div()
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
            .child("Dates, rewatches and notes")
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
                this.pages.anime.entry_open = !this.pages.anime.entry_open;
                cx.notify();
            }));
        let details = if open {
            Some(self.entry_details(theme, id, &row, cx))
        } else {
            None
        };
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

    /// The folded part of the list panel: dates, rewatches, notes and removal.
    fn entry_details(
        &mut self,
        theme: &Theme,
        id: AnimeId,
        row: &crate::state::Row,
        cx: &mut Context<Self>,
    ) -> Div {
        let labelled = |label: &'static str, control: AnyElement| {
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
        };
        let date = |label: &'static str,
                    value: seiton_core::FuzzyDate,
                    start: bool,
                    cx: &mut Context<Self>| {
            let key = if start {
                "anime-started"
            } else {
                "anime-completed"
            };
            labelled(
                label,
                date_field(
                    theme,
                    key,
                    self.dates.view(key),
                    value,
                    "Not set",
                    130.0,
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
                ),
            )
        };
        let rewatching = row.entry.status.is_rewatching();
        let rewatch = btn_ghost(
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
                s.edit_entry(
                    id,
                    |e| {
                        if rewatching {
                            e.status = ListStatus::Completed;
                        } else {
                            // Rewatch resets progress (MEDIA-10).
                            e.status = ListStatus::Repeating;
                            e.progress = 0;
                        }
                    },
                    cx,
                )
            })
        }));
        let repeat = row.entry.repeat;
        let title = row.title.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(10.0))
                    .child(date("Started", row.entry.started_at, true, cx))
                    .child(date("Completed", row.entry.completed_at, false, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .child(match repeat {
                        1 => "Rewatched once".to_string(),
                        n => format!("Rewatched {n} times"),
                    })
                    .child(rewatch),
            )
            .child(labelled(
                "Notes",
                text_input(theme, &self.pages.anime.form.notes).into_any_element(),
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        btn_ghost(theme, "Remove from list...")
                            .text_color(theme.danger)
                            .id("anime-remove")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm = Some(Confirm::Remove {
                                    anime: id,
                                    title: title.clone(),
                                });
                                cx.notify();
                            })),
                    )
                    .child(
                        btn_ghost(theme, "Save notes")
                            .border_1()
                            .border_color(theme.border_strong)
                            .id("anime-save-notes")
                            .on_click(cx.listener(move |this, _, _, cx| this.save_notes(id, cx))),
                    ),
            )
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
            None => (chip(theme.text_faint, Icon::Check, "Synced"), None),
            Some(q) if q.in_flight => (chip(theme.text_muted, Icon::Sync, "Sending..."), None),
            Some(q) if q.last_error.is_some() => {
                let error = q.last_error.clone().unwrap_or_default();
                let when = format_relative_time(q.next_attempt_at, now, "");
                let warning = div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(theme.warning.opacity(0.12))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.warning)
                    .child(
                        icon(Icon::Warning)
                            .size(px(12.0))
                            .mt(px(2.0))
                            .text_color(theme.warning),
                    )
                    .child(div().flex_1().min_w_0().child(format!(
                        "AniList refused the last change: {error} (retry {when})"
                    )))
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
    fn anime_synopsis(&self, theme: &Theme, anime: &Anime, cx: &mut Context<Self>) -> Div {
        let synopsis = seiton_core::html::strip_html(&anime.description);
        let long = synopsis.chars().count() > SYNOPSIS_COLLAPSE_CHARS
            || synopsis.lines().count() > SYNOPSIS_LINES;
        let open = self.pages.anime.synopsis_open;
        section(theme, "Synopsis")
            .child(
                div()
                    .max_w(px(SYNOPSIS_MAX_W))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .line_height(ui_size(21.0))
                    .text_color(theme.text_muted)
                    .when(long && !open, |el| el.line_clamp(SYNOPSIS_LINES))
                    .child(if synopsis.is_empty() {
                        "No synopsis.".to_string()
                    } else {
                        synopsis
                    }),
            )
            .when(long, |el| {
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
                            this.pages.anime.synopsis_open = !this.pages.anime.synopsis_open;
                            cx.notify();
                        })),
                )
            })
    }

    /// MEDIA-09: format, episodes, dates, studios, producers and synonyms.
    fn anime_details(&self, theme: &Theme, anime: &Anime) -> Div {
        let now = AppState::now();
        let episodes = match (anime.total_episodes(), anime.duration.filter(|d| *d > 0)) {
            (Some(n), Some(d)) => format!("{n} × {}", format_duration_minutes(d, "")),
            (Some(n), None) => n.to_string(),
            (None, Some(d)) => format!("? × {}", format_duration_minutes(d, "")),
            (None, None) => "?".to_string(),
        };
        let mut lines: Vec<(&str, String)> = vec![
            ("Format", format_name(anime.format).to_string()),
            ("Episodes", episodes),
            ("Status", airing_status_name(anime.status).to_string()),
        ];
        if let Some(next) = anime.next_airing {
            lines.push((
                "Next episode",
                format!(
                    "Episode {} {}",
                    next.episode,
                    format_relative_time(next.airing_at, now, "")
                ),
            ));
        }
        lines.push((
            "Aired",
            format_date_range(&anime.start_date, &anime.end_date, "Unknown"),
        ));
        lines.push(("Season", format_season(&anime.season_info(), "Unknown")));
        let join = |v: &[String], sep: &str| (!v.is_empty()).then(|| v.join(sep));
        if let Some(s) = join(&anime.studios, ", ") {
            lines.push(("Studios", s));
        }
        if let Some(s) = join(&anime.producers, ", ") {
            lines.push(("Producers", s));
        }
        if let Some(s) = join(&anime.synonyms, "; ") {
            lines.push(("Synonyms", s));
        }
        section(theme, "Details").children(lines.into_iter().map(|(k, v)| info_line(theme, k, v)))
    }

    /// AniList's own links (streaming sites, official site), from a refresh.
    fn anime_links(&self, theme: &Theme, anime: &Anime, cx: &mut Context<Self>) -> Option<Div> {
        let links = self.pages.anime.links.get(&anime.id)?.clone();
        if links.is_empty() {
            return None;
        }
        Some(section(theme, "Links").child(
            div().flex().flex_row().flex_wrap().gap(px(6.0)).children(
                links.into_iter().enumerate().map(|(i, l)| {
                    let url = l.url;
                    action_button(theme, Icon::ArrowRight, l.site, true)
                        .id(("anime-link", i))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            if seiton_core::links::is_web_url(&url) {
                                cx.open_url(&url);
                            }
                        }))
                }),
            ),
        ))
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
        let rows: Vec<_> = anime
            .relations
            .iter()
            .map(|r| {
                let known = state
                    .row(r.id)
                    .map(|row| row.anime.clone())
                    .or_else(|| self.pages.anime.hints.get(&r.id).cloned());
                // Prefer the user's title choice when the related anime is known locally.
                let title = state
                    .row(r.id)
                    .map(|row| row.title.clone())
                    .or_else(|| known.as_ref().map(|a| state.title_of(a)))
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| match r.title.is_empty() {
                        true => SharedString::from(format!("#{}", r.id)),
                        false => SharedString::from(r.title.clone()),
                    });
                let on_list = state.row(r.id).map(|row| row.entry.status.group().name());
                (r.clone(), title, on_list, known)
            })
            .collect();
        let mut list = section(theme, "Related");
        for (i, (rel, title, on_list, known)) in rows.into_iter().enumerate() {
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
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(ink(0.05)))
                    .child(poster(theme, ("anime-relation-poster", i), source, 34.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().child(title.clone()))
                            .child(
                                div()
                                    .text_size(ui_size(layout::TEXT_SMALL))
                                    .text_color(theme.text_faint)
                                    .child(caption),
                            ),
                    )
                    .when_some(on_list, |el, status| {
                        el.child(
                            div()
                                .flex_none()
                                .text_size(ui_size(layout::TEXT_SMALL))
                                .text_color(theme.accent)
                                .child(status),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.page_anime(rel.id, cx).is_none() {
                            // Enough to show the page until the refresh lands.
                            let mut hint = Anime::new(rel.id);
                            hint.titles.user_preferred = title.to_string();
                            hint.format = rel.format;
                            hint.status = rel.status;
                            this.pages.anime.hint(hint);
                        }
                        this.open_details(rel.id, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.open_menu(
                                ContextMenu {
                                    anime: rel.id,
                                    position: ev.position,
                                },
                                cx,
                            )
                        }),
                    ),
            );
        }
        Some(list)
    }

    /// MEDIA-11: display title, extra names and folder, folded to a one-line summary since
    /// they are set once and rarely changed.
    fn anime_recognition(&self, theme: &Theme, id: AnimeId, cx: &mut Context<Self>) -> Div {
        let open = self.pages.anime.recognition_open;
        let user = self
            .state
            .read(cx)
            .user
            .get(&id)
            .cloned()
            .unwrap_or_default();
        let mut summary: Vec<String> = Vec::new();
        if !user.display_title.is_empty() {
            summary.push("Own title".into());
        }
        if !user.folder.is_empty() {
            summary.push(format!("Folder {}", user.folder));
        }
        match user.synonyms.len() {
            0 => {}
            1 => summary.push("1 extra name".into()),
            n => summary.push(format!("{n} extra names")),
        }
        let summary = if summary.is_empty() {
            "Nothing set".to_string()
        } else {
            summary.join(" · ")
        };
        let form = &self.pages.anime.form;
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
                            .child("Recognition"),
                    )
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .truncate()
                            .child(summary),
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
                this.pages.anime.recognition_open = !this.pages.anime.recognition_open;
                cx.notify();
            }));
        let save = btn_ghost(theme, "Save")
            .border_1()
            .border_color(theme.border_strong)
            .id("anime-save-recognition")
            .on_click(cx.listener(move |this, _, _, cx| this.save_recognition(id, cx)));
        card(theme).p(px(12.0)).child(header).when(open, |el| {
            el.child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child("How Seiton finds this anime in file names and your library."),
            )
            .child(field("Display title", &form.display_title))
            .child(field("Extra names", &form.synonyms))
            .child(field("Folder", &form.folder))
            .child(div().flex().flex_row().justify_end().child(save))
        })
    }
}

/// Score, episodes and popularity under the title: (value, label).
fn hero_stats(anime: &Anime) -> Vec<(String, String)> {
    let mut stats = Vec::new();
    if let Some(s) = anime.average_score.filter(|s| *s > 0) {
        stats.push((format!("{s}%"), "average".to_string()));
    }
    if let Some(n) = anime.total_episodes() {
        let label = match anime.duration.filter(|d| *d > 0) {
            Some(d) => format!("episodes · {}", format_duration_minutes(d, "")),
            None => "episodes".to_string(),
        };
        stats.push((n.to_string(), label));
    }
    if let Some(p) = anime.popularity.filter(|p| *p > 0) {
        stats.push((format_number(p as i64, "-"), "on AniList lists".to_string()));
    }
    stats
}

/// Average and mean score as bars, with the popularity.
fn anime_scores(theme: &Theme, anime: &Anime) -> Option<Div> {
    let bars: Vec<(&'static str, u8)> =
        [("Average", anime.average_score), ("Mean", anime.mean_score)]
            .into_iter()
            .filter_map(|(label, s)| s.filter(|s| *s > 0).map(|s| (label, s.min(100))))
            .collect();
    if bars.is_empty() {
        return None;
    }
    let header = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(section_title(theme, "Scores"))
        .when_some(anime.popularity.filter(|p| *p > 0), |el, p| {
            el.child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child(format!("{} on lists", format_number(p as i64, "-"))),
            )
        });
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(header)
            .children(bars.into_iter().map(|(label, s)| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .child(
                        div()
                            .w(px(64.0))
                            .flex_none()
                            .text_color(theme.text_muted)
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h(px(5.0))
                            .rounded(px(3.0))
                            .bg(ink(0.10))
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(f32::from(s) / 100.0))
                                    .rounded(px(3.0))
                                    .bg(theme.success),
                            ),
                    )
                    .child(
                        div()
                            .w(px(36.0))
                            .flex_none()
                            .flex()
                            .justify_end()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(format!("{s}%")),
                    )
            })),
    )
}

/// The tags AniList lists for the anime (spoilers as the settings allow).
fn anime_tags(theme: &Theme, anime: &Anime) -> Option<Div> {
    let tags: Vec<String> = anime.visible_tags().map(|t| t.name.clone()).collect();
    (!tags.is_empty()).then(|| section(theme, "Tags").child(chips(theme, tags)))
}

/// A quiet button with a leading icon; `outline` adds a border for the second action.
fn action_button(theme: &Theme, glyph: Icon, label: impl Into<SharedString>, outline: bool) -> Div {
    let (muted, text) = (theme.text_muted, theme.text);
    div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .text_size(ui_size(layout::TEXT_BODY))
        .cursor_pointer()
        .text_color(if outline { text } else { muted })
        .when(outline, |el| {
            el.border_1().border_color(theme.border_strong)
        })
        .hover(move |s| s.text_color(text).bg(ink(0.06)))
        .child(icon(glyph).size(px(14.0)).text_color(muted))
        .child(label.into())
}

fn chips(theme: &Theme, items: impl IntoIterator<Item = String>) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(6.0))
        .children(items.into_iter().map(|label| {
            div()
                .px(px(9.0))
                .py(px(2.0))
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .bg(ink(0.06))
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .child(label)
        }))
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
