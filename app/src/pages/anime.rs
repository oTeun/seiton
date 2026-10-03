//! Anime page (issue #2, MEDIA-09/10/11): banner, information, list entry, recognition
//! settings and the episode list, as a page of the main window with back/forward history.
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
use seiton_ui::button::{btn_danger, btn_ghost, btn_primary, icon_button};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::text_input;
use seiton_ui::menu::{float, popover_card, select_row, select_trigger};
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, hairline, ink, layout};
use seiton_ui::typography::ui_size;

use super::list_actions::MenuSub;
use super::{section_title, text_field};
use crate::nav::Page;
use crate::shell::{Confirm, ContextMenu, Shell};
use crate::state::AppState;

/// Opening an anime again within this long does not refetch it (F5 still does).
const REFRESH_AFTER: Duration = Duration::from_secs(5 * 60);
/// Anime remembered from search results, relations and refreshes before the oldest go.
const MAX_HINTS: usize = 200;
const POSTER_W: f32 = crate::posters::MAX_POSTER_W;
const BANNER_H: f32 = 340.0;
/// How far the poster reaches up into the banner.
const POSTER_OVERLAP: f32 = 130.0;
/// Synopses longer than this start collapsed to [`SYNOPSIS_LINES`] lines.
const SYNOPSIS_COLLAPSE_CHARS: usize = 320;
const SYNOPSIS_LINES: usize = 4;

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

    /// MEDIA-11: display title, recognition synonyms, folder; plus the entry notes.
    fn save_personal(&mut self, id: AnimeId, cx: &mut Context<Self>) {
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
        let notes = f.notes.read(cx).value().to_string();
        self.state.update(cx, |s, cx| {
            let settings = AnimeUserSettings {
                display_title,
                synonyms,
                folder,
            };
            if let Err(e) = s.services.store.set_anime_user(id, &settings) {
                s.flash(format!("Could not save: {e}"), true);
            }
            if s.row(id).is_some_and(|r| r.entry.notes != notes) {
                s.edit_entry(id, |e| e.notes = notes, cx);
            } else {
                s.reload_list();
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

    /// The page: banner, header with actions, list entry, then information and episodes.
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
            .child(self.anime_hero(&theme, &anime, cx))
            .child(
                div()
                    .px(px(24.0))
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .child(self.anime_entry(&theme, &anime, window, cx))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_start()
                            .gap(px(16.0))
                            .child(
                                div()
                                    .flex_grow(2.0)
                                    .flex_basis(px(420.0))
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(16.0))
                                    .child(self.anime_synopsis(&theme, &anime, cx))
                                    .child(self.anime_episodes(&theme, &anime, cx)),
                            )
                            .child(
                                div()
                                    .flex_grow(1.0)
                                    .flex_basis(px(280.0))
                                    .max_w(px(380.0))
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(16.0))
                                    .child(self.anime_personal(&theme, id, cx))
                                    .child(self.anime_info(&theme, &anime, cx))
                                    .children(self.anime_relations(&theme, &anime, cx)),
                            ),
                    ),
            );
        seiton_ui::scroll::scroll_column("anime-scroll", &self.scroll, body).into_any_element()
    }

    /// Banner with the poster, titles and the page actions.
    fn anime_hero(&mut self, theme: &Theme, anime: &Anime, cx: &mut Context<Self>) -> Div {
        let id = anime.id;
        let banner = self.banner_of(anime, cx);
        let source = self.poster_of(anime, cx);
        let state = self.state.read(cx);
        let title = state.title_of(anime);
        let in_list = state.row(id).is_some();
        let mut alt: Vec<String> = alt_titles(&anime.titles, &title);
        alt.dedup();
        let summary = [
            format_name(anime.format).to_string(),
            anime
                .total_episodes()
                .map(|n| format!("{n} episodes"))
                .unwrap_or_default(),
            airing_status_name(anime.status).to_string(),
            format_season(&anime.season_info(), ""),
        ]
        .into_iter()
        .filter(|s| !s.is_empty() && s != "Unknown")
        .collect::<Vec<_>>()
        .join(" · ");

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

        let action = |key: &'static str, glyph: Icon, label: &'static str| {
            btn_ghost(theme, label)
                .id(key)
                .gap(px(6.0))
                .child(icon(glyph).size(px(14.0)).text_color(theme.text_muted))
        };
        let next = state
            .row(id)
            .map(|r| seiton_library::next_episode_number(Some(&r.entry), anime.total_episodes()));
        let mut actions = div().flex().flex_row().flex_wrap().gap(px(6.0));
        if let Some(n) = next {
            actions = actions.child(
                btn_primary(theme, format!("Play episode {n}"))
                    .id("anime-play-next")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |s, cx| s.play_next(id, cx));
                    })),
            );
        } else if !in_list {
            actions = actions.child(
                btn_primary(theme, "Add to Planning")
                    .id("anime-add-planning")
                    .on_click({
                        let anime = anime.clone();
                        cx.listener(move |this, _, _, cx| {
                            this.state.update(cx, |s, cx| {
                                s.add_to_list(&anime, ListStatus::Planning, cx)
                            });
                        })
                    }),
            );
        }
        if let Some(url) = anime.trailer_url() {
            actions = actions.child(
                action("anime-trailer", Icon::Play, "Watch trailer")
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
            );
        }
        actions = actions
            .child(
                action("anime-folder", Icon::Folder, "Open folder").on_click(cx.listener(
                    move |this, _, _, cx| this.state.update(cx, |s, cx| s.open_folder(id, cx)),
                )),
            )
            .child(
                action("anime-torrents", Icon::Cloud, "Find torrents").on_click(
                    cx.listener(move |this, _, window, cx| this.open_find_torrents(id, window, cx)),
                ),
            )
            // SET-APP-06 / MEDIA-05: the context menu's link submenus, anchored here.
            .child(
                action("anime-search-on", Icon::Search, "Search on").on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.open_link_menu(id, MenuSub::Search, ev, cx);
                    }),
                ),
            )
            .when(self.has_external_links(cx), |el| {
                el.child(
                    action("anime-external", Icon::ArrowRight, "External links").on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.open_link_menu(id, MenuSub::External, ev, cx);
                        }),
                    ),
                )
            })
            .child(
                action("anime-anilist", Icon::ArrowRight, "AniList")
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&id.anilist_url()))),
            )
            .child(
                icon_button(theme, Icon::Sync, self.pages.anime.refreshing != Some(id))
                    .id("anime-refresh")
                    .on_click(cx.listener(move |this, _, _, cx| this.refresh_anime(id, cx))),
            );

        div().flex().flex_col().child(banner_el).child(
            div()
                .relative()
                .px(px(24.0))
                .mt(px(-POSTER_OVERLAP))
                .pb(px(16.0))
                .flex()
                .flex_row()
                .items_end()
                .gap(px(20.0))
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
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(ui_size(layout::TEXT_PAGE_TITLE + 4.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .line_height(ui_size(28.0))
                                .child(title),
                        )
                        .children(alt.into_iter().map(|a| {
                            div()
                                .text_size(ui_size(layout::TEXT_SMALL))
                                .text_color(theme.text_muted)
                                .truncate()
                                .child(a)
                        }))
                        .child(
                            div()
                                .pt(px(2.0))
                                .text_size(ui_size(layout::TEXT_BODY))
                                .text_color(theme.text_muted)
                                .child(summary),
                        )
                        .child(div().pt(px(10.0)).child(actions)),
                ),
        )
    }

    fn has_external_links(&self, cx: &Context<Self>) -> bool {
        !seiton_core::links::parse_external_links(&self.state.read(cx).settings.list.external_links)
            .is_empty()
    }

    fn open_link_menu(
        &mut self,
        id: AnimeId,
        sub: MenuSub,
        ev: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        self.open_menu(
            ContextMenu {
                anime: id,
                position: ev.position,
            },
            cx,
        );
        self.pages.list.menu_sub = Some(sub);
        cx.stop_propagation();
    }

    /// MEDIA-10: the list entry (status, progress, score, dates, rewatch) and its sync state,
    /// or the add buttons.
    fn anime_entry(
        &mut self,
        theme: &Theme,
        anime: &Anime,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = anime.id;
        let state = self.state.read(cx);
        let Some(row) = state.row(id).cloned() else {
            let mut buttons = div().flex().flex_row().flex_wrap().gap(px(6.0));
            // Only the common two; the status can be changed right after adding.
            for group in [ListGroup::Watching, ListGroup::Planning] {
                let anime = anime.clone();
                buttons = buttons.child(
                    btn_ghost(theme, group.name())
                        .id(ElementId::from(SharedString::from(format!(
                            "anime-add-{}",
                            group.name()
                        ))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state
                                .update(cx, |s, cx| s.add_to_list(&anime, group.status(), cx));
                        })),
                );
            }
            return card(theme).child(section_title(theme, "My list")).child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .child("Not on your list. Add it as"),
                    )
                    .child(buttons),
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
            .w(px(150.0))
            .child(
                select_trigger(theme, group.name(), status_open)
                    .id("anime-status")
                    .on_click(cx.listener(toggle("anime-status"))),
            )
            .when(status_open, |el| {
                let menu = popover_card(theme)
                    .w(px(150.0))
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
                el.child(float("anime-status-menu", menu, 34.0))
            });
        let current_score = row.entry.score;
        let score_select = div()
            .relative()
            .w(px(96.0))
            .child(
                select_trigger(theme, fmt.format_or(current_score, "-"), score_open)
                    .id("anime-score")
                    .on_click(cx.listener(toggle("anime-score"))),
            )
            .when(score_open, |el| {
                let menu = popover_card(theme).w(px(96.0)).max_h(px(300.0)).children(
                    fmt.steps().into_iter().map(|(v, l)| {
                        select_row(
                            theme,
                            if v == 0 { "-".to_string() } else { l },
                            v == current_score,
                        )
                        .id(ElementId::from(SharedString::from(format!(
                            "anime-score-{v}"
                        ))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_open = None;
                            this.state.update(cx, |s, cx| s.set_score(id, v, cx));
                        }))
                    }),
                );
                el.child(float("anime-score-menu", menu, 34.0))
            });
        let total = anime.total_episodes();
        let progress =
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    icon_button(theme, Icon::Minus, row.entry.progress > 0)
                        .id("anime-dec")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.update(cx, |s, cx| s.increment(id, -1, cx))
                        })),
                )
                .child(div().min_w(px(64.0)).text_center().child(
                    seiton_core::format::format_progress(row.entry.progress, total),
                ))
                .child(
                    icon_button(
                        theme,
                        Icon::Plus,
                        total.is_none_or(|t| row.entry.progress < t),
                    )
                    .id("anime-inc")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |s, cx| s.increment(id, 1, cx))
                    })),
                );
        let rewatching = row.entry.status.is_rewatching();
        let labelled = |label: &'static str, control: Div| {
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
            let set = move |clear: bool| {
                move |this: &mut Self,
                      _: &gpui::ClickEvent,
                      _: &mut Window,
                      cx: &mut Context<Self>| {
                    let v = if clear {
                        seiton_core::FuzzyDate::EMPTY
                    } else {
                        AppState::today()
                    };
                    this.state.update(cx, |s, cx| {
                        s.edit_entry(
                            id,
                            |e| {
                                if start {
                                    e.started_at = v;
                                } else {
                                    e.completed_at = v;
                                }
                            },
                            cx,
                        )
                    })
                }
            };
            let key = if start { "start" } else { "finish" };
            labelled(
                label,
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(div().min_w(px(84.0)).child(value.display("-")))
                    .child(
                        btn_ghost(theme, "Today")
                            .id(ElementId::from(SharedString::from(format!(
                                "anime-{key}-today"
                            ))))
                            .on_click(cx.listener(set(false))),
                    )
                    .when(!value.is_empty(), |el| {
                        el.child(
                            btn_ghost(theme, "Clear")
                                .id(ElementId::from(SharedString::from(format!(
                                    "anime-{key}-clear"
                                ))))
                                .on_click(cx.listener(set(true))),
                        )
                    }),
            )
        };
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
        let title = row.title.clone();
        card(theme)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(section_title(theme, "My list"))
                    .child(self.sync_chip(theme, id, queued.as_ref(), now, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_end()
                    .gap(px(20.0))
                    .child(labelled("Status", status_select))
                    .child(labelled("Episodes", progress))
                    .child(labelled("Score", score_select))
                    .child(date("Started", row.entry.started_at, true, cx))
                    .child(date("Completed", row.entry.completed_at, false, cx))
                    .child(labelled(
                        "Rewatched",
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(format!("{}x", row.entry.repeat))
                            .child(rewatch),
                    ))
                    .child(div().flex_1())
                    .child(
                        btn_danger(theme, "Remove from list...")
                            .id("anime-remove")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm = Some(Confirm::Remove {
                                    anime: id,
                                    title: title.clone(),
                                });
                                cx.notify();
                            })),
                    ),
            )
    }

    /// Whether the entry is on AniList, waiting in the update queue, or failed (SYNC-11).
    fn sync_chip(
        &self,
        theme: &Theme,
        id: AnimeId,
        queued: Option<&QueueItem>,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Div {
        let chip = |color: gpui::Hsla, glyph: Icon, text: String| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(color)
                .child(icon(glyph).size(px(12.0)).text_color(color))
                .child(text)
        };
        match queued {
            None => chip(theme.text_faint, Icon::Check, "Synced with AniList".into()),
            Some(q) if q.in_flight => chip(theme.text_muted, Icon::Sync, "Sending...".into()),
            Some(q) if q.last_error.is_some() => {
                let error = q.last_error.clone().unwrap_or_default();
                let when = format_relative_time(q.next_attempt_at, now, "");
                chip(
                    theme.warning,
                    Icon::Warning,
                    format!("Not synced: {error} (retry {when})"),
                )
                .max_w(px(520.0))
                .child(
                    btn_ghost(theme, "Retry now")
                        .id("anime-retry")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.read(cx).services.sync.retry_now(id);
                            cx.notify();
                        })),
                )
            }
            Some(_) => chip(
                theme.text_muted,
                Icon::Cloud,
                "Waiting to sync with AniList".into(),
            ),
        }
    }

    /// The synopsis; long ones start clamped with a "Show more" toggle.
    fn anime_synopsis(&self, theme: &Theme, anime: &Anime, cx: &mut Context<Self>) -> Div {
        let synopsis = seiton_core::html::strip_html(&anime.description);
        let long = synopsis.chars().count() > SYNOPSIS_COLLAPSE_CHARS
            || synopsis.lines().count() > SYNOPSIS_LINES;
        let open = self.pages.anime.synopsis_open;
        card(theme)
            .child(section_title(theme, "Synopsis"))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .line_height(ui_size(20.0))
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

    /// MEDIA-09: format, episodes, dates, studios, genres, tags, scores, links.
    fn anime_info(&self, theme: &Theme, anime: &Anime, cx: &mut Context<Self>) -> Div {
        let now = AppState::now();
        let mut lines: Vec<(&str, String)> = vec![
            ("Format", format_name(anime.format).to_string()),
            (
                "Episodes",
                anime
                    .total_episodes()
                    .map_or("?".to_string(), |n| n.to_string()),
            ),
        ];
        if anime.duration.is_some() {
            lines.push((
                "Duration",
                format_duration_minutes(anime.duration.unwrap_or(0), "Unknown"),
            ));
        }
        lines.push(("Status", airing_status_name(anime.status).to_string()));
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
        lines.push(("Season", format_season(&anime.season_info(), "Unknown")));
        lines.push((
            "Aired",
            format_date_range(&anime.start_date, &anime.end_date, "Unknown"),
        ));
        let join = |v: &[String], sep: &str| (!v.is_empty()).then(|| v.join(sep));
        if let Some(s) = join(&anime.studios, ", ") {
            lines.push(("Studios", s));
        }
        if let Some(s) = join(&anime.producers, ", ") {
            lines.push(("Producers", s));
        }
        if let Some(s) = join(&anime.genres, ", ") {
            lines.push(("Genres", s));
        }
        let tags: Vec<String> = anime.visible_tags().map(|t| t.name.clone()).collect();
        if let Some(s) = join(&tags, ", ") {
            lines.push(("Tags", s));
        }
        lines.push((
            "Average score",
            seiton_core::score::format_average(anime.average_score, "-"),
        ));
        lines.push((
            "Mean score",
            seiton_core::score::format_average(anime.mean_score, "-"),
        ));
        if let Some(p) = anime.popularity {
            lines.push(("Popularity", format_number(p as i64, "-")));
        }
        if let Some(s) = join(&anime.synonyms, "; ") {
            lines.push(("Synonyms", s));
        }
        let links = self
            .pages
            .anime
            .links
            .get(&anime.id)
            .cloned()
            .unwrap_or_default();
        card(theme)
            .child(section_title(theme, "Information"))
            .children(lines.into_iter().map(|(k, v)| info_line(theme, k, v)))
            .when(!links.is_empty(), |el| {
                el.child(
                    div()
                        .pt(px(6.0))
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(4.0))
                        .children(links.into_iter().enumerate().map(|(i, l)| {
                            let url = l.url;
                            btn_ghost(theme, l.site)
                                .id(("anime-link", i))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    if seiton_core::links::is_web_url(&url) {
                                        cx.open_url(&url);
                                    }
                                }))
                        })),
                )
            })
    }

    /// Prequel, sequel and the other related anime; each opens its page.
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
                // Prefer the user's title choice when the related anime is known locally.
                let known = state
                    .row(r.id)
                    .map(|row| row.title.clone())
                    .or_else(|| self.pages.anime.hints.get(&r.id).map(|a| state.title_of(a)));
                let title =
                    known
                        .filter(|t| !t.is_empty())
                        .unwrap_or_else(|| match r.title.is_empty() {
                            true => SharedString::from(format!("#{}", r.id)),
                            false => SharedString::from(r.title.clone()),
                        });
                (r.clone(), title, state.row(r.id).is_some())
            })
            .collect();
        let mut list = card(theme).child(section_title(theme, "Related"));
        for (i, (rel, title, in_list)) in rows.into_iter().enumerate() {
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
                    .gap(px(8.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .mx(px(-8.0))
                    .rounded(px(layout::CONTROL_RADIUS))
                    .cursor_pointer()
                    .hover(|s| s.bg(ink(0.05)))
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
                    .when(in_list, |el| {
                        el.child(icon(Icon::List).size(px(12.0)).text_color(theme.text_faint))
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

    /// MEDIA-11: recognition settings and the entry notes.
    fn anime_personal(&self, theme: &Theme, id: AnimeId, cx: &mut Context<Self>) -> Div {
        let form = &self.pages.anime.form;
        let in_list = self.state.read(cx).row(id).is_some();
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
        card(theme)
            .child(section_title(theme, "Recognition and notes"))
            .child(field("Display title", &form.display_title))
            .child(field("Synonyms", &form.synonyms))
            .child(field("Folder", &form.folder))
            .when(in_list, |el| el.child(field("Notes", &form.notes)))
            .child(
                div().flex().flex_row().justify_end().child(
                    btn_ghost(theme, "Save")
                        .id("anime-save-personal")
                        .on_click(cx.listener(move |this, _, _, cx| this.save_personal(id, cx))),
                ),
            )
    }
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
        .gap(px(8.0))
        .text_size(ui_size(layout::TEXT_SMALL))
        .border_b_1()
        .border_color(hairline(0.04))
        .pb(px(4.0))
        .child(
            div()
                .w(px(96.0))
                .flex_none()
                .text_color(theme.text_faint)
                .child(SharedString::from(label.to_string())),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(theme.text_muted)
                .child(value),
        )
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
