//! "Find torrents" drawer (spec 9.7, 12, 14.6): provider, smart search with episode and
//! batch options, results with episode previews and multi-select download. Laid out top to
//! bottom in the order it is used (issue #50); the per-anime search title (MEDIA-13) is
//! no longer edited here. Styled after the Seiton design system's FindTorrentsDialog
//! (issue #103): sections split by hairlines, the provider fused into the query field and
//! 36 px controls.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use seiton_core::AnimeId;
use seiton_torrent::AnimeLookup as _;
use seiton_torrent::download::FileSelection;
use seiton_torrent::magnet::TorrentFileEntry;
use seiton_torrent::search::{
    DownloadInfo, SmartSearchOptions, TorrentPreview, download_info, provider_settings,
    should_look_for_batches,
};
use seiton_torrent::{SearchRequest, SearchResponse};
use seiton_ui::badge::{badge, badge_accent, badge_success, notice_chip};
use seiton_ui::button::{btn_ghost, btn_primary, btn_primary_enabled, icon_button};
use seiton_ui::dialog::{dialog_card, dialog_title, modal_dismissable, text_tooltip};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::{Theme, layout, wash};
use seiton_ui::toggle::toggle_switch;
use seiton_ui::typography::{MONO_FONT, ui_size};

use super::quiet_label;
use super::torrents::{MenuAnchor, caption, checkbox, read_input, select_box_with, set_input};
use super::torrents_filters::new_input;
use crate::nav::Page;
use crate::shell::Shell;
use crate::state::AppState;

/// Provider select value that searches every provider (replaces "Search across providers").
const ALL_PROVIDERS: &str = "*all";

/// Shown instead of results when no source can search.
const NO_PROVIDERS: &str =
    "No search providers. Add a source with a search URL in Settings > Torrents.";

/// Ids of the sources the drawer can search, in source order.
fn searchable_ids(sources: &[seiton_torrent::FeedSource]) -> Vec<String> {
    sources
        .iter()
        .filter(|s| provider_settings(&s.id, s.search_url.is_some()).can_search)
        .map(|s| s.id.clone())
        .collect()
}

/// The provider the drawer opens with, given the saved `search_source_id` and the searchable
/// ids. Empty when nothing can search; the drawer then shows "No search providers".
fn initial_provider(saved: &str, searchable: &[String]) -> String {
    let keep = if saved == ALL_PROVIDERS {
        // "All providers" is only offered when there is more than one to search.
        searchable.len() > 1
    } else {
        searchable.iter().any(|id| id == saved)
    };
    if keep {
        saved.to_string()
    } else {
        searchable.first().cloned().unwrap_or_default()
    }
}

/// Height of the search row, destination and footer buttons (design: 36 px).
const CONTROL_H: f32 = 36.0;
/// Horizontal padding of the dialog's sections.
const SECTION_PX: f32 = 20.0;

/// A field frame for one or more fused controls: 36 px, strong outline, input fill.
fn field_frame(theme: &Theme) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .h(px(CONTROL_H))
        .flex()
        .flex_row()
        .rounded(px(layout::CONTROL_RADIUS))
        .border_1()
        .border_color(theme.border_strong)
        .bg(theme.input_bg)
        .overflow_hidden()
}

/// A bare [`Input`] filling the rest of a [`field_frame`].
fn field_input(theme: &Theme, state: &Entity<InputState>, size: f32) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .px(px(12.0))
        .flex()
        .items_center()
        .text_size(ui_size(size))
        .text_color(theme.text)
        .child(Input::new(state))
}

/// Shapes a button recipe into the dialog's 36 px button.
fn sized(button: gpui::Div) -> gpui::Div {
    button
        .h(px(CONTROL_H))
        .px(px(16.0))
        .py_0()
        .rounded(px(layout::CONTROL_RADIUS))
        .font_weight(gpui::FontWeight::SEMIBOLD)
}

/// The provider select's trigger, fused into the right end of the query field. The field
/// clips its children, so the focus ring is drawn inset (an outer ring would be cut off).
fn provider_segment(theme: &Theme, label: SharedString, open: bool) -> gpui::Div {
    let hover = theme.surface_raised_hover;
    let ring = seiton_ui::focus::ring(theme, true);
    seiton_ui::focus::control(div(), theme)
        .focus_visible(move |s| s.shadow(ring))
        .size_full()
        .rounded_r(px(layout::CONTROL_RADIUS - 1.0))
        // Open, the menu hangs off this corner (MenuAnchor::Attached).
        .when(open, |el| el.rounded_br(px(0.0)))
        .px(px(12.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .border_l_1()
        .border_color(theme.border_strong)
        .bg(if open {
            theme.surface_raised_hover
        } else {
            theme.surface_raised
        })
        .hover(move |s| s.bg(hover))
        .text_size(ui_size(layout::TEXT_BODY))
        .text_color(theme.text)
        .cursor_pointer()
        .child(div().min_w_0().truncate().child(label))
        .child(
            icon(Icon::ChevronDown)
                .size(px(14.0))
                .text_color(theme.text_muted),
        )
}

/// A dialog section below the header: hairline on top.
fn section(theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .px(px(SECTION_PX))
        .border_t_1()
        .border_color(theme.border)
}

pub struct FindDrawer {
    media_id: AnimeId,
    title: SharedString,
    provider: String,
    smart: bool,
    query: Entity<InputState>,
    /// The query field's starting text (the anime's title). Searched as "no custom query"
    /// so smart search keeps building its own season-aware title.
    default_query: String,
    episode: Entity<InputState>,
    /// Highest episode the stepper goes to; `None` when the count is unknown.
    episode_max: Option<u32>,
    batch: bool,
    info: DownloadInfo,
    is_movie: bool,
    results: Vec<TorrentPreview>,
    /// The query the last search actually sent (the built smart query), for the empty state.
    searched: String,
    stale: bool,
    /// The smart query found nothing; these are the plain title search's results (#50).
    broadened: bool,
    selected: Vec<usize>,
    loading: bool,
    error: Option<String>,
    destination: Entity<InputState>,
    smart_select: bool,
    generation: u64,
    /// Bumped on every query/episode edit; a search runs 500 ms after the last one.
    debounce: u64,
    /// "Select files..." (14.6) for the selected result.
    files: Option<FilesView>,
    /// "Add to my list (Planning)" (14.6, D-38); shown when the anime is not in the list.
    add_to_list: bool,
    in_list: bool,
    api_client: bool,
}

struct FilesView {
    /// Result index the list belongs to.
    index: usize,
    loading: bool,
    files: Result<Vec<TorrentFileEntry>, String>,
    /// Unchecked file indices (sent as `Deselect`).
    unchecked: Vec<u32>,
}

/// The typed query, or empty while it is still the prefilled title.
fn custom_query(d: &FindDrawer, cx: &gpui::App) -> String {
    let typed = d.query.read(cx).value().trim().to_string();
    if typed == d.default_query.trim() {
        String::new()
    } else {
        typed
    }
}

fn seeders_badge(theme: &Theme, n: i64) -> gpui::Div {
    let text = if n < 0 {
        "?".to_string()
    } else {
        n.to_string()
    };
    let b = badge(theme, text);
    if n >= 20 {
        b.text_color(theme.success)
    } else if n >= 5 {
        b.text_color(theme.warning)
    } else {
        b.text_color(theme.danger)
    }
}

impl Shell {
    /// Open the drawer for an anime (anime page button, anime context menu).
    pub(crate) fn open_find_torrents(
        &mut self,
        id: AnimeId,
        episode: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (view, provider, available) = self.state.update(cx, |s, _| {
            // The source cache is otherwise only filled by the Torrents page and Settings, so
            // opening this from an anime page first left the provider menu empty (#103).
            s.refresh_torrent_settings();
            let lookup = s.torrent_lookup();
            let searchable = searchable_ids(&s.torrent.sources);
            (
                lookup.anime(id).cloned(),
                initial_provider(&s.torrent.settings.discovery.search_source_id, &searchable),
                s.available_episodes(id),
            )
        });
        let Some(view) = view else {
            self.state.update(cx, |s, cx| {
                s.flash("This anime is not cached yet; open its page first.", true);
                cx.notify();
            });
            return;
        };
        let info = download_info(&view, &available, 0);
        // An episode cube asks for its own episode (#108); otherwise the first one missing.
        let episode = episode.unwrap_or_else(|| {
            info.episodes_to_download
                .first()
                .copied()
                .unwrap_or(view.last_watched + 1)
        });
        let batch =
            should_look_for_batches(&info, available.len(), view.date_end, AppState::today());
        let has_search = self
            .state
            .read(cx)
            .torrent
            .sources
            .iter()
            .find(|s| s.id == provider)
            .is_some_and(|s| s.search_url.is_some());
        let smart = provider_settings(&provider, has_search).can_smart_search;
        let dest = self.default_destination(id, cx);
        let (in_list, api_client) = {
            let s = self.state.read(cx);
            (
                s.row(id).is_some(),
                s.torrent.settings.download.client != seiton_torrent::ClientKind::External,
            )
        };
        let title: SharedString = view.preferred_title.clone().into();
        // The title is real text, not a placeholder, so it can be edited instead of retyped.
        let query = new_input(window, cx, &title);
        let default_query = title.to_string();
        let episode_input = new_input(window, cx, &episode.to_string());
        // Centre the number between the stepper's arrows; the row's justify_center only
        // centres the input box, not the text drawn inside it.
        episode_input.update(cx, |i, cx| i.set_text_align(gpui::TextAlign::Center, cx));
        // Query and episode searches are debounced by 500 ms (9.7).
        for input in [&query, &episode_input] {
            cx.subscribe(input, |this, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.debounce_find(cx);
                }
            })
            .detach();
        }
        self.pages.torrents.find = Some(FindDrawer {
            media_id: id,
            title,
            provider,
            smart,
            query,
            default_query,
            episode: episode_input,
            episode_max: view.episode_count.filter(|n| *n > 0),
            batch,
            is_movie: view.is_movie_or_single_episode(),
            info,
            results: Vec::new(),
            searched: String::new(),
            stale: false,
            broadened: false,
            selected: Vec::new(),
            loading: false,
            error: None,
            destination: new_input(window, cx, &dest.display().to_string()),
            smart_select: false,
            generation: 0,
            debounce: 0,
            files: None,
            add_to_list: !in_list,
            in_list,
            api_client,
        });
        self.run_find(false, cx);
    }

    fn debounce_find(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.pages.torrents.find.as_mut() else {
            return;
        };
        d.debounce += 1;
        let ticket = d.debounce;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(500))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .pages
                    .torrents
                    .find
                    .as_ref()
                    .is_some_and(|d| d.debounce == ticket)
                {
                    this.run_find(false, cx);
                }
            });
        })
        .detach();
    }

    /// Episode stepper (buttons, Up/Down): move by `delta`, clamped to 1..=episodes (open
    /// ended when the count is unknown), and search like typing does.
    fn step_episode(&mut self, delta: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.pages.torrents.find.as_ref() else {
            return;
        };
        let current: i64 = d.episode.read(cx).value().trim().parse().unwrap_or(0);
        let max = d.episode_max.map_or(i64::MAX, i64::from);
        let next = (current + delta).clamp(1, max.max(1));
        if next == current {
            return;
        }
        let e = d.episode.clone();
        set_input(&e, next.to_string(), window, cx);
        self.debounce_find(cx);
        cx.notify();
    }

    /// "Select files...": read the file list of the selected result's `.torrent`.
    fn load_find_files(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.pages.torrents.find.as_mut() else {
            return;
        };
        let Some(&index) = d.selected.first() else {
            return;
        };
        let Some(link) = d.results.get(index).map(|p| p.torrent.item.link.clone()) else {
            return;
        };
        d.files = Some(FilesView {
            index,
            loading: true,
            files: Ok(Vec::new()),
            unchecked: Vec::new(),
        });
        let svc = self.state.read(cx).services.torrents.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move { svc.torrent_files(&link).await });
        cx.spawn(async move |this, cx| {
            let r = match task.await {
                Ok(r) => r,
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(f) = this
                    .pages
                    .torrents
                    .find
                    .as_mut()
                    .and_then(|d| d.files.as_mut())
                    .filter(|f| f.index == index)
                {
                    f.loading = false;
                    f.files = r;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn run_find(&mut self, fresh: bool, cx: &mut Context<Self>) {
        let searchable: Vec<(String, bool)> = self
            .state
            .read(cx)
            .torrent
            .sources
            .iter()
            .filter_map(|s| {
                let p = provider_settings(&s.id, s.search_url.is_some());
                p.can_search.then(|| (s.id.clone(), p.can_smart_search))
            })
            .collect();
        let Some(d) = self.pages.torrents.find.as_mut() else {
            return;
        };
        if d.provider.is_empty() {
            // No source can search: say so instead of silently searching a fallback.
            d.generation += 1;
            d.loading = false;
            d.results.clear();
            d.error = Some(NO_PROVIDERS.into());
            cx.notify();
            return;
        }
        let providers = if d.provider == ALL_PROVIDERS {
            // The service checks smart support on the first provider only, so a
            // smart-capable one leads; the others fall back to a plain search.
            let mut all = searchable;
            all.sort_by_key(|(_, smart)| !smart);
            all.into_iter().map(|(id, _)| id).collect()
        } else {
            vec![d.provider.clone()]
        };
        let req = SearchRequest {
            media_id: d.media_id,
            providers,
            smart: d.smart,
            options: SmartSearchOptions {
                query: custom_query(d, cx),
                batch: d.batch,
                episode_number: d.episode.read(cx).value().trim().parse().unwrap_or(0),
            },
            fresh,
        };
        d.loading = true;
        d.error = None;
        d.generation += 1;
        let generation = d.generation;
        let svc = self.state.read(cx).services.torrents.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move { svc.search_torrents(req).await });
        cx.spawn(async move |this, cx| {
            let r: Result<SearchResponse, String> = match task.await {
                Ok(r) => r,
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                let Some(d) = this.pages.torrents.find.as_mut() else {
                    return;
                };
                if d.generation != generation {
                    return;
                }
                d.loading = false;
                d.selected.clear();
                match r {
                    Ok(resp) => {
                        d.stale = resp.stale;
                        d.searched = resp.query;
                        d.broadened = resp.broadened;
                        d.results = resp.torrents;
                    }
                    Err(e) => {
                        d.broadened = false;
                        d.results.clear();
                        d.error = Some(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn find_download(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.pages.torrents.find.as_ref() else {
            return;
        };
        let torrents: Vec<_> = d
            .selected
            .iter()
            .filter_map(|i| d.results.get(*i).map(|p| p.torrent.clone()))
            .collect();
        if torrents.is_empty() {
            return;
        }
        let dest = read_input(&d.destination, cx);
        let smart = d.smart_select && torrents.len() == 1 && torrents[0].is_batch;
        let deselect = d
            .files
            .as_ref()
            .filter(|f| torrents.len() == 1 && d.selected.first() == Some(&f.index))
            .map(|f| f.unchecked.clone())
            .filter(|u| !u.is_empty());
        let selection = if smart {
            Some(FileSelection::Episodes(d.info.episodes_to_download.clone()))
        } else {
            deselect.map(FileSelection::Deselect)
        };
        let n = torrents.len();
        let media = d.media_id;
        let add_to_list = d.add_to_list && !d.in_list;
        self.state.update(cx, |s, cx| {
            s.services.torrents.download_results(
                &torrents,
                Some(media),
                (!dest.is_empty()).then(|| PathBuf::from(dest)),
                selection,
                add_to_list,
            );
            s.flash(
                if n == 1 {
                    "Queued 1 torrent.".to_string()
                } else {
                    format!("Queued {n} torrents.")
                },
                false,
            );
            cx.notify();
        });
        self.pages.torrents.find = None;
        cx.notify();
    }

    pub(crate) fn render_find_drawer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).clone();
        let open = self.pages.torrents.open.clone();
        let sources: Vec<(String, SharedString, bool)> = self
            .state
            .read(cx)
            .torrent
            .sources
            .iter()
            .filter_map(|s| {
                let p = provider_settings(&s.id, s.search_url.is_some());
                p.can_search
                    .then(|| (s.id.clone(), s.name.clone().into(), p.can_smart_search))
            })
            .collect();
        let d = self.pages.torrents.find.as_ref()?;
        let all = d.provider == ALL_PROVIDERS;
        let can_smart = sources
            .iter()
            .any(|(id, _, s)| *s && (all || *id == d.provider));
        let provider_name: SharedString = if all {
            "All providers".into()
        } else {
            sources
                .iter()
                .find(|(id, _, _)| *id == d.provider)
                .map(|(_, n, _)| n.clone())
                .unwrap_or_else(|| d.provider.clone().into())
        };
        let mut provider_options: Vec<(String, SharedString)> = sources
            .iter()
            .map(|(id, n, _)| (id.clone(), n.clone()))
            .collect();
        if sources.len() > 1 {
            provider_options.push((ALL_PROVIDERS.to_string(), "All providers".into()));
        }
        let smart_ids: Vec<String> = sources
            .iter()
            .filter(|(_, _, s)| *s)
            .map(|(id, _, _)| id.clone())
            .collect();
        let provider_open = !sources.is_empty() && open.as_deref() == Some("find-provider");
        let provider_sel = if sources.is_empty() {
            // An empty menu reads as broken; name the state instead (#103 item 1).
            div()
                .w(px(150.0))
                .h_full()
                .px(px(12.0))
                .flex()
                .items_center()
                .border_l_1()
                .border_color(theme.border_strong)
                .text_size(ui_size(layout::TEXT_BODY))
                .text_color(theme.text_muted)
                .child(div().min_w_0().truncate().child("No search providers"))
                .into_any_element()
        } else {
            select_box_with(
                &theme,
                open.as_deref(),
                "find-provider",
                150.0,
                &d.provider,
                provider_options,
                move |this, v, _, cx| {
                    let smart = if v == ALL_PROVIDERS {
                        !smart_ids.is_empty()
                    } else {
                        smart_ids.contains(&v)
                    };
                    if let Some(d) = this.pages.torrents.find.as_mut() {
                        d.provider = v;
                        d.smart = smart;
                    }
                    this.run_find(false, cx);
                },
                provider_segment,
                MenuAnchor::Attached,
                cx,
            )
        };
        let switch = |key: &'static str,
                      label: &str,
                      on: bool,
                      enabled: bool,
                      f: fn(&mut FindDrawer),
                      cx: &mut Context<Self>| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .when(!enabled, |el| el.opacity(0.4))
                .child(
                    toggle_switch(&theme, key, on)
                        .id(ElementId::from(SharedString::from(format!("{key}-sw"))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !enabled {
                                return;
                            }
                            if let Some(d) = this.pages.torrents.find.as_mut() {
                                f(d);
                            }
                            this.run_find(false, cx);
                        })),
                )
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_BODY))
                        .text_color(theme.text)
                        .child(label.to_string()),
                )
        };
        let smart_el = switch(
            "find-smart",
            "Smart search",
            d.smart,
            can_smart,
            |d| d.smart = !d.smart,
            cx,
        );
        let smart_el = if can_smart {
            smart_el.into_any_element()
        } else {
            div()
                .id("find-smart-tip")
                .tooltip(text_tooltip("This provider does not support smart search."))
                .child(smart_el)
                .into_any_element()
        };

        // Header: title (the anime muted) and close.
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .px(px(SECTION_PX))
            .py(px(layout::SPACE_LG))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .child(dialog_title(&theme, "Find torrents").flex_none())
                    .child(
                        dialog_title(&theme, format!("· {}", d.title))
                            .min_w_0()
                            .truncate()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_muted),
                    ),
            )
            .child(
                icon_button(&theme, Icon::Close, true)
                    .size(px(28.0))
                    .border_1()
                    .border_color(theme.border)
                    .id("find-close")
                    .tooltip(text_tooltip("Close (Esc or click outside)"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pages.torrents.find = None;
                        cx.notify();
                    })),
            );

        // Search row: the query with the provider fused on its right, then Search.
        let query_row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_SM))
            .child(
                field_frame(&theme)
                    .when(provider_open, |el| el.rounded_br(px(0.0)))
                    .child(field_input(&theme, &d.query, layout::TEXT_FIELD))
                    .child(provider_sel),
            )
            .child(
                sized(btn_primary(&theme, "Search"))
                    .id("find-search")
                    .on_click(cx.listener(|this, _, _, cx| this.run_find(false, cx))),
            );

        // Episode stepper: ‹ n ›, Up/Down while the field has focus. The capture handlers
        // run before the input's own (single-line, no-op) MoveUp/MoveDown.
        let ep: u32 = d.episode.read(cx).value().trim().parse().unwrap_or(0);
        let can_down = ep > 1;
        let can_up = d.episode_max.is_none_or(|m| ep < m);
        let step_btn =
            |id: &'static str, glyph: Icon, enabled: bool, delta: i64| {
                icon_button(&theme, glyph, enabled)
                    .size(px(26.0))
                    .id(id)
                    .when(enabled, |el| {
                        el.on_click(cx.listener(move |this, _, window, cx| {
                            this.step_episode(delta, window, cx)
                        }))
                    })
            };
        let stepper = field_frame(&theme)
            .flex_none()
            .w(px(96.0))
            .h(px(28.0))
            .items_center()
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                cx.stop_propagation();
                this.step_episode(1, window, cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                cx.stop_propagation();
                this.step_episode(-1, window, cx);
            }))
            .child(step_btn("find-ep-down", Icon::ChevronLeft, can_down, -1))
            .child(
                field_input(&theme, &d.episode, layout::TEXT_BODY)
                    .px_0()
                    .justify_center()
                    .font_weight(gpui::FontWeight::SEMIBOLD),
            )
            .child(step_btn("find-ep-up", Icon::ChevronRight, can_up, 1));

        // Filter row: smart search, then its episode and batch options.
        let filters = div()
            .mt(px(layout::SPACE_MD))
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .child(smart_el)
            .when(d.smart, |el| {
                el.child(
                    div()
                        .flex_none()
                        .w(px(1.0))
                        .h(px(18.0))
                        .mx(px(layout::SPACE_MD))
                        .bg(theme.border_strong),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(layout::SPACE_SM))
                        .mr(px(layout::SPACE_MD))
                        .text_size(ui_size(layout::TEXT_BODY))
                        .child("Episode")
                        .child(stepper),
                )
                .child(switch(
                    "find-batch",
                    "Batch",
                    d.batch,
                    true,
                    |d| d.batch = !d.batch,
                    cx,
                ))
            });

        // Results.
        let mut results = div().flex().flex_col();
        for (i, p) in d.results.iter().enumerate() {
            let t = &p.torrent;
            let on = d.selected.contains(&i);
            let date = t.date.get(..10).unwrap_or(&t.date).to_string();
            let mut badges = div().flex().flex_row().gap(px(4.0)).flex_none();
            if !t.resolution.is_empty() {
                badges = badges.child(badge(&theme, t.resolution.clone()));
            }
            if t.is_batch {
                badges = badges.child(badge_accent(&theme, "Batch"));
            }
            if t.is_best_release {
                badges = badges.child(badge_success(&theme, "Best"));
            }
            if t.confirmed {
                badges = badges.child(badge_accent(&theme, "Confirmed"));
            }
            if let Some(e) = p.episode {
                badges = badges.child(badge(&theme, format!("Ep {e}")));
            }
            results = results.child(
                div()
                    .id(ElementId::from(SharedString::from(format!("find-r-{i}"))))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(12.0))
                    .py(px(9.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .when(on, |el| el.bg(theme.selected_bg()))
                    .when(!on, |el| el.hover(|s| s.bg(wash(0.03))))
                    .child(checkbox(&theme, on))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(ui_size(layout::TEXT_SMALL))
                                    .child(SharedString::from(t.name.clone())),
                            )
                            .child(caption(
                                &theme,
                                format!("{} · {} · {}", t.release_group, t.formatted_size, date),
                            )),
                    )
                    .child(badges)
                    .child(seeders_badge(&theme, t.seeders))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(d) = this.pages.torrents.find.as_mut() {
                            if let Some(p) = d.selected.iter().position(|x| *x == i) {
                                d.selected.remove(p);
                            } else {
                                d.selected.push(i);
                            }
                            // The file list belongs to a single selected torrent.
                            if d.selected.len() != 1 {
                                d.files = None;
                            }
                        }
                        cx.notify();
                    })),
            );
        }
        let status: AnyElement = if d.loading {
            caption(&theme, "Searching...").into_any_element()
        } else if let Some(e) = &d.error {
            notice_chip(&theme, true, e.clone()).into_any_element()
        } else if d.results.is_empty() {
            caption(&theme, format!("No results · {provider_name}")).into_any_element()
        } else if d.stale {
            // Offline is a normal state: grey, not the red chip (redesign).
            quiet_label(&theme, Icon::Cloud, "Offline · cached results").into_any_element()
        } else if d.broadened {
            // The smart query matched nothing, so the service ran the plain title search.
            caption(
                &theme,
                format!(
                    "No exact matches, showing broader results · {} torrents · {provider_name}",
                    d.results.len()
                ),
            )
            .into_any_element()
        } else {
            caption(
                &theme,
                format!("{} torrents · {provider_name}", d.results.len()),
            )
            .into_any_element()
        };
        let well_header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .pl(px(12.0))
            .pr(px(8.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(theme.border)
            .child(div().flex_1().min_w_0().child(status))
            .child(
                icon_button(&theme, Icon::Sync, true)
                    .id("find-refresh")
                    .tooltip(text_tooltip("Search again, bypassing the cache"))
                    .on_click(cx.listener(|this, _, _, cx| this.run_find(true, cx))),
            );
        // The empty state says what was searched and what to try next (issue #50).
        let empty = (!d.loading && d.error.is_none() && d.results.is_empty()).then(|| {
            let typed = custom_query(d, cx);
            let what = if !typed.is_empty() {
                "No torrents found for this query".to_string()
            } else if d.smart && d.batch {
                "No batch torrents found for this anime".to_string()
            } else if d.smart {
                format!(
                    "No torrents found for episode {}",
                    d.episode.read(cx).value().trim()
                )
            } else {
                "No torrents found for this anime's title".to_string()
            };
            // "All providers" is only offered with more than one search provider (review).
            let all = all || sources.len() < 2;
            // A broadened search already ran the plain search: turning Smart search off won't help.
            let smart = d.smart && !d.broadened;
            let hint = match (smart, d.batch, all) {
                (true, true, false) => {
                    "Try turning Batch or Smart search off, or pick \u{201c}All providers\u{201d}."
                }
                (true, true, true) => "Try turning Batch or Smart search off.",
                (true, false, false) => {
                    "Try turning Smart search off, or pick \u{201c}All providers\u{201d}."
                }
                (true, false, true) => "Try turning Smart search off.",
                (false, _, false) => "Try another query, or pick \u{201c}All providers\u{201d}.",
                (false, _, true) => "Try another query.",
            };
            // What was searched, in mono: the query the provider got, else what was typed.
            let searched = if !d.searched.is_empty() {
                d.searched.clone()
            } else if typed.is_empty() {
                d.title.to_string()
            } else {
                typed
            };
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .py(px(32.0))
                .px(px(layout::SPACE_LG))
                .text_center()
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_BODY))
                        .text_color(theme.text)
                        .child(SharedString::from(what)),
                )
                .child(
                    div()
                        .font_family(MONO_FONT)
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(searched)),
                )
                .child(caption(&theme, SharedString::new_static(hint)))
        });

        // Download footer (14.6).
        let n = d.selected.len();
        let single_batch = n == 1
            && d.results
                .get(d.selected[0])
                .is_some_and(|p| p.torrent.is_batch);
        let can_smart_select = single_batch
            && !d.is_movie
            && d.info.can_batch
            && !d.info.episodes_to_download.is_empty()
            && !d.info.batch_all;
        // "Select files..." (14.6): API clients, one torrent, no smart select.
        let can_pick_files = n == 1
            && d.api_client
            && !(can_smart_select && d.smart_select)
            && d.results.get(d.selected[0]).is_some_and(|p| {
                !p.torrent.item.link.is_empty() && !p.torrent.item.link.starts_with("magnet:")
            });
        let files_view = d
            .files
            .as_ref()
            .filter(|f| n == 1 && f.index == d.selected[0])
            .map(|f| {
                let body: AnyElement = if f.loading {
                    caption(
                        &theme,
                        SharedString::new_static("Reading the torrent file..."),
                    )
                    .into_any_element()
                } else {
                    match &f.files {
                        Err(e) => notice_chip(&theme, true, e.clone()).into_any_element(),
                        Ok(files) => {
                            let total = files.len();
                            let kept = total - f.unchecked.len().min(total);
                            div()
                                .flex()
                                .flex_col()
                                .child(caption(&theme, format!("{kept} of {total} files selected")))
                                .child(
                                    div()
                                        .id("find-files")
                                        .max_h(px(180.0))
                                        .overflow_y_scroll()
                                        .children(files.iter().map(|file| {
                                            let idx = file.index;
                                            let on = !f.unchecked.contains(&idx);
                                            div()
                                                .id(ElementId::from(SharedString::from(format!(
                                                    "find-file-{idx}"
                                                ))))
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(8.0))
                                                .py(px(3.0))
                                                .cursor_pointer()
                                                .hover(|s| s.bg(wash(0.03)))
                                                .child(checkbox(&theme, on))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_size(ui_size(layout::TEXT_SMALL))
                                                        .child(SharedString::from(
                                                            file.path.clone(),
                                                        )),
                                                )
                                                .child(caption(
                                                    &theme,
                                                    seiton_torrent::util::format_size(file.size),
                                                ))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(f) = this
                                                        .pages
                                                        .torrents
                                                        .find
                                                        .as_mut()
                                                        .and_then(|d| d.files.as_mut())
                                                    {
                                                        if let Some(p) = f
                                                            .unchecked
                                                            .iter()
                                                            .position(|x| *x == idx)
                                                        {
                                                            f.unchecked.remove(p);
                                                        } else {
                                                            f.unchecked.push(idx);
                                                        }
                                                    }
                                                    cx.notify();
                                                }))
                                        })),
                                )
                                .into_any_element()
                        }
                    }
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .p(px(8.0))
                    .rounded(px(layout::CONTROL_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .child(body)
            });
        // Destination with a folder picker.
        let dest_e = d.destination.clone();
        let destination = div()
            .flex()
            .flex_col()
            .gap(px(layout::SPACE_XS))
            .child(caption(&theme, SharedString::new_static("Save to")))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(layout::SPACE_SM))
                    .child(field_frame(&theme).child(field_input(
                        &theme,
                        &d.destination,
                        layout::TEXT_BODY,
                    )))
                    .child(
                        icon_button(&theme, Icon::Folder, true)
                            .size(px(CONTROL_H))
                            .border_1()
                            .border_color(theme.border_strong)
                            .bg(theme.surface_raised)
                            .id("find-browse")
                            .tooltip(text_tooltip("Choose folder"))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
                                    files: false,
                                    directories: true,
                                    multiple: false,
                                    prompt: Some("Destination".into()),
                                });
                                let dest_e = dest_e.clone();
                                cx.spawn(async move |this, cx| {
                                    let Ok(Ok(Some(p))) = rx.await else { return };
                                    let Some(p) = p.into_iter().next() else {
                                        return;
                                    };
                                    let _ = this.update_in(cx, |_, window, cx| {
                                        set_input(&dest_e, p.display().to_string(), window, cx)
                                    });
                                })
                                .detach();
                            })),
                    ),
            );
        let footer = div()
            .flex()
            .flex_col()
            .gap(px(layout::SPACE_SM))
            .child(destination)
            .when(can_smart_select, |el| {
                el.child(switch(
                    "find-smart-select",
                    "Smart select: automatically select the missing episodes",
                    d.smart_select,
                    true,
                    |d| d.smart_select = !d.smart_select,
                    cx,
                ))
            })
            .when(can_pick_files && files_view.is_none(), |el| {
                el.child(
                    div().flex().flex_row().child(
                        btn_ghost(&theme, SharedString::new_static("Select files..."))
                            .id("find-select-files")
                            .on_click(cx.listener(|this, _, _, cx| this.load_find_files(cx))),
                    ),
                )
            })
            .children(files_view.filter(|_| can_pick_files))
            .when(!d.in_list, |el| {
                el.child(
                    div()
                        .id("find-add-list")
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .child(checkbox(&theme, d.add_to_list))
                        .child(caption(
                            &theme,
                            SharedString::new_static("Add to my list (Planning)"),
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(d) = this.pages.torrents.find.as_mut() {
                                d.add_to_list = !d.add_to_list;
                            }
                            cx.notify();
                        })),
                )
            });

        // Actions: the one link that leaves the drawer, and the primary download.
        let media = d.media_id;
        let actions = div()
            .mt(px(layout::SPACE_MD))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_SM))
            .child(
                sized(btn_ghost(&theme, "Search the feed for this anime"))
                    .px(px(8.0))
                    .font_weight(gpui::FontWeight::NORMAL)
                    .child(icon(Icon::ArrowRight).size(px(14.0)))
                    .id("find-feed")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pages.torrents.find = None;
                        this.pages.torrents.tab = super::torrents::TorTab::Feed;
                        this.state.update(cx, |s, cx| {
                            s.services.torrents.search_anime(media);
                            s.navigate(Page::Torrents, cx);
                        });
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
            .child(
                sized(btn_primary_enabled(
                    &theme,
                    if n == 1 {
                        "Download 1 torrent".to_string()
                    } else {
                        format!("Download {n} torrents")
                    },
                    n > 0,
                ))
                .id("find-download")
                .on_click(cx.listener(|this, _, _, cx| this.find_download(cx))),
            );

        // Results well: status and refresh on top, the list fills the remaining height.
        let well = div()
            .mt(px(layout::SPACE_MD))
            .flex_1()
            // Small enough that the footer still fits at the 900x600 minimum window.
            .min_h(px(120.0))
            .flex()
            .flex_col()
            .rounded(px(layout::CARD_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.input_bg)
            .overflow_hidden()
            .child(well_header)
            .child(
                div()
                    .id("find-results")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(empty)
                    .child(results),
            );

        let viewport = window.viewport_size();
        // Sections split by hairlines (design: header, search, footer), not boxes in boxes.
        let card = dialog_card(&theme)
            .w(px(720.0))
            .h(viewport.height - px(96.0))
            .max_h(px(760.0))
            .p_0()
            .gap_0()
            .id("find-card")
            .child(header)
            .child(
                section(&theme)
                    .flex_1()
                    .min_h_0()
                    .py(px(layout::SPACE_LG))
                    .child(query_row)
                    .child(filters)
                    .child(well),
            )
            .child(
                section(&theme)
                    .pt(px(layout::SPACE_MD))
                    .pb(px(layout::SPACE_LG))
                    .child(footer)
                    .child(actions),
            );
        Some(modal_dismissable(
            "find-modal",
            viewport,
            div().child(card),
            cx.listener(|this, _, _, cx| {
                this.pages.torrents.find = None;
                cx.notify();
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn initial_provider_keeps_a_searchable_saved_provider() {
        assert_eq!(
            initial_provider("animetosho", &ids(&["nyaa", "animetosho"])),
            "animetosho"
        );
        assert_eq!(
            initial_provider(ALL_PROVIDERS, &ids(&["nyaa", "animetosho"])),
            ALL_PROVIDERS
        );
    }

    #[test]
    fn initial_provider_falls_back_to_the_first_searchable() {
        assert_eq!(
            initial_provider("gone", &ids(&["nyaa", "animetosho"])),
            "nyaa"
        );
        assert_eq!(initial_provider("", &ids(&["nyaa"])), "nyaa");
        // "All providers" is not offered with a single provider.
        assert_eq!(initial_provider(ALL_PROVIDERS, &ids(&["nyaa"])), "nyaa");
    }

    #[test]
    fn initial_provider_is_empty_without_providers() {
        assert_eq!(initial_provider("nyaa", &[]), "");
        assert_eq!(initial_provider(ALL_PROVIDERS, &[]), "");
    }

    #[test]
    fn builtin_sources_are_searchable() {
        let ids = searchable_ids(&seiton_torrent::feed::builtin_sources());
        assert!(ids.contains(&"nyaa".to_string()));
        assert!(ids.contains(&"animetosho".to_string()));
    }
}
