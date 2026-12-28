//! "Find torrents" drawer (spec 9.7, 12, 14.6): provider, smart search with episode and
//! batch options, results with episode previews and multi-select download. Laid out top to
//! bottom in the order it is used (issue #50); the per-anime search title (MEDIA-13) is
//! no longer edited here. Styled after the Seiton design system's FindTorrentsDialog
//! (issue #103): sections split by hairlines, the provider fused into the query field and
//! 36 px controls. Episode and Batch are one choice, and the selection is kept across
//! searches, so results for several episodes can be downloaded together.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{
    AnyElement, Context, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use seiton_core::AnimeId;
use seiton_torrent::download::{CandidateDownload, FileSelection};
use seiton_torrent::magnet::TorrentFileEntry;
use seiton_torrent::pick::labels;
use seiton_torrent::search::{
    DownloadInfo, ProviderTorrent, SmartSearchOptions, TorrentPreview, download_info,
    format_episodes, provider_settings, should_look_for_batches,
};
use seiton_torrent::{
    DownloadResult, INSPECT_CONCURRENCY, InspectOutcome, SearchRequest, SearchResponse,
};
use seiton_ui::badge::{badge, badge_accent, badge_success, notice_chip};
use seiton_ui::button::{btn_ghost, btn_primary, btn_primary_enabled, icon_button};
use seiton_ui::cut_text::cut_text;
use seiton_ui::dialog::{dialog_card, dialog_title, modal_dismissable, text_tooltip};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::{Theme, layout, wash};
use seiton_ui::toggle::toggle_switch;
use seiton_ui::typography::{tabular, ui_size};

use super::TorrentsPage;
use super::widgets::{
    MenuAnchor, caption, checkbox, new_input, read_input, select_box_with, set_input,
};
use crate::episode_downloads::RowDownloadState;
use crate::pages::quiet_label;
use crate::pages::releases::{
    PREFER_HINT, can_star, release_facts, release_seeds, release_size, row_state_label, star_button,
};
use crate::state::AppState;

/// Provider select value that searches every provider (replaces "Search across providers").
const ALL_PROVIDERS: &str = "*all";

/// Shown instead of results when no source can search.
const NO_PROVIDERS: &str = "Choose where to search in Settings \u{203a} Torrents.";

/// Ids of the sources the drawer can search, in source order.
fn searchable_ids(sources: &[seiton_torrent::FeedSource]) -> Vec<String> {
    sources
        .iter()
        .filter(|s| provider_settings(&s.id, s.search_url.is_some()).can_search)
        .map(|s| s.id.clone())
        .collect()
}

/// The provider the drawer opens with, given the saved `search_source_id` and the searchable
/// ids. Empty when the saved source was deleted or nothing can search; the drawer never silently
/// switches to another site.
fn initial_provider(saved: &str, searchable: &[String]) -> String {
    let keep = if saved == ALL_PROVIDERS {
        // "All providers" is only offered when there is more than one to search.
        searchable.len() > 1
    } else {
        searchable.iter().any(|id| id == saved)
    };
    if keep {
        saved.to_string()
    } else if saved.is_empty() || saved == ALL_PROVIDERS {
        searchable.first().cloned().unwrap_or_default()
    } else {
        String::new()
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
        .child(div().min_w_0().truncate().child(cut_text(label)))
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

/// Approximate row height in the results list, used to inspect only rows on screen.
const RESULT_ROW_H: f32 = 54.0;

struct InspectCancel {
    cancelled: Arc<AtomicBool>,
    notify: Arc<tokio::sync::Notify>,
}

impl InspectCancel {
    fn new() -> Self {
        InspectCancel {
            cancelled: Arc::new(AtomicBool::new(false)),
            notify: Arc::new(tokio::sync::Notify::new()),
        }
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }
}

pub(super) struct FindDrawer {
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
    /// What tells each of `results` from the others of its group and quality.
    labels: Vec<String>,
    results_scroll: ScrollHandle,
    /// Episode number requested by the current search (0 = batch / plain search).
    wanted_episode: u32,
    /// `selection_key`s already inspected or queued for the current search.
    inspected: HashSet<String>,
    /// Stopped for this search after HTTP 429.
    inspect_rate_limited: bool,
    inspect_running: bool,
    inspect_pause_next: bool,
    inspect_cancel: Option<InspectCancel>,
    /// The query the last search actually sent (the built smart query), for the empty state.
    searched: String,
    stale: bool,
    /// The smart query found nothing; these are the plain title search's results (#50).
    broadened: bool,
    /// Picked results in click order. They are kept by value, so the selection survives new
    /// searches (#103 item 4) and can hold results that are no longer on screen.
    selected: Vec<TorrentPreview>,
    /// The footer's list of everything selected is expanded.
    selection_open: bool,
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

impl Drop for FindDrawer {
    fn drop(&mut self) {
        if let Some(c) = &self.inspect_cancel {
            c.cancel();
        }
    }
}

struct FilesView {
    /// [`selection_key`] of the torrent the list belongs to.
    key: String,
    loading: bool,
    files: Result<Vec<TorrentFileEntry>, String>,
    /// Episode numbers per file index, resolved off the UI thread when files load.
    file_episodes: HashMap<u32, Vec<u32>>,
    /// Unchecked file indices (sent as `Deselect`).
    unchecked: Vec<u32>,
}

impl FilesView {
    fn chosen_episodes(&self) -> Vec<u32> {
        let Ok(files) = &self.files else {
            return Vec::new();
        };
        let mut eps: Vec<u32> = files
            .iter()
            .filter(|f| !self.unchecked.contains(&f.index))
            .flat_map(|f| self.file_episodes.get(&f.index).into_iter().flatten())
            .copied()
            .collect();
        eps.sort_unstable();
        eps.dedup();
        eps
    }
}

/// Identifies a result across searches and providers: the info hash when known, else the
/// feed item's stable key, else the link.
fn selection_key(t: &ProviderTorrent) -> String {
    let hash = t.info_hash.trim();
    if !hash.is_empty() {
        format!("h:{}", hash.to_ascii_lowercase())
    } else if !t.item.key.is_empty() {
        format!("k:{}", t.item.key)
    } else {
        format!("l:{}", t.item.link)
    }
}

/// Add `p` to the selection, or take it out when it is already in.
fn toggle_selected(selected: &mut Vec<TorrentPreview>, p: &TorrentPreview) {
    let key = selection_key(&p.torrent);
    if let Some(i) = selected
        .iter()
        .position(|s| selection_key(&s.torrent) == key)
    {
        selected.remove(i);
    } else {
        selected.push(p.clone());
    }
}

/// The episode a search asks for; 0 is none. A batch search has no episode, and neither do
/// movies and single episodes, which hide the Episode control (#103 item 5).
fn search_episode(batch: bool, is_movie: bool, typed: &str) -> u32 {
    if batch || is_movie {
        0
    } else {
        typed.trim().parse().unwrap_or(0)
    }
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

impl TorrentsPage {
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
            let source = &s.torrent.settings.discovery.search_source_id;
            let searchable = searchable_ids(&s.torrent.sources);
            (
                s.services.torrents.anime_view(id),
                initial_provider(source, &searchable),
                [s.owned_episodes(id), s.episodes_on_their_way(id)].concat(),
            )
        });
        let Some(view) = view else {
            self.state.update(cx, |s, cx| {
                s.flash("Open this anime's page first to load its details.", true);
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
        let is_movie = view.is_movie_or_single_episode();
        // Movies and single episodes have neither Episode nor Batch (#103 item 5).
        let batch = !is_movie
            && should_look_for_batches(&info, available.len(), view.date_end, AppState::today());
        let has_search = self
            .state
            .read(cx)
            .torrent
            .sources
            .iter()
            .find(|s| s.id == provider)
            .is_some_and(|s| s.search_url.is_some());
        let smart = provider_settings(&provider, has_search).can_smart_search;
        // The same destination a feed download of this anime gets (14.3).
        let dest = self
            .state
            .read(cx)
            .services
            .torrents
            .destination(Some(&view), "")
            .map(|(p, _)| p)
            .unwrap_or_default();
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
        self.ui.find = Some(FindDrawer {
            media_id: id,
            title,
            provider,
            smart,
            query,
            default_query,
            episode: episode_input,
            episode_max: view.episode_count.filter(|n| *n > 0),
            batch,
            is_movie,
            info,
            results: Vec::new(),
            labels: Vec::new(),
            results_scroll: ScrollHandle::new(),
            wanted_episode: 0,
            inspected: HashSet::new(),
            inspect_rate_limited: false,
            inspect_running: false,
            inspect_pause_next: false,
            inspect_cancel: None,
            searched: String::new(),
            stale: false,
            broadened: false,
            selected: Vec::new(),
            selection_open: false,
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
        let Some(d) = self.ui.find.as_mut() else {
            return;
        };
        d.debounce += 1;
        let ticket = d.debounce;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(500))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.ui.find.as_ref().is_some_and(|d| d.debounce == ticket) {
                    this.run_find(false, cx);
                }
            });
        })
        .detach();
    }

    /// Episode stepper (buttons, Up/Down): move by `delta`, clamped to 1..=episodes (open
    /// ended when the count is unknown), and search like typing does.
    fn step_episode(&mut self, delta: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.ui.find.as_ref() else {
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
        let Some(d) = self.ui.find.as_mut() else {
            return;
        };
        let Some(t) = d.selected.first().map(|p| &p.torrent) else {
            return;
        };
        let (key, hash, link, media_id) = (
            selection_key(t),
            t.info_hash.clone(),
            t.item.link.clone(),
            d.media_id,
        );
        d.files = Some(FilesView {
            key: key.clone(),
            loading: true,
            files: Ok(Vec::new()),
            file_episodes: HashMap::new(),
            unchecked: Vec::new(),
        });
        let svc = self.state.read(cx).services.torrents.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move {
            let files = svc.torrent_files_cached(&hash, &link).await?;
            let eps = svc.file_episode_map(media_id, &files);
            Ok::<_, String>((files, eps))
        });
        cx.spawn(async move |this, cx| {
            let r = match task.await {
                Ok(r) => r,
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(f) = this
                    .ui
                    .find
                    .as_mut()
                    .and_then(|d| d.files.as_mut())
                    .filter(|f| f.key == key)
                {
                    f.loading = false;
                    match r {
                        Ok((files, eps)) => {
                            f.files = Ok(files);
                            f.file_episodes = eps;
                        }
                        Err(e) => {
                            f.files = Err(e);
                            f.file_episodes.clear();
                        }
                    }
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
        let Some(d) = self.ui.find.as_mut() else {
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
        let wanted = search_episode(d.batch, d.is_movie, &d.episode.read(cx).value());
        let req = SearchRequest {
            media_id: d.media_id,
            providers,
            smart: d.smart,
            options: SmartSearchOptions {
                query: custom_query(d, cx),
                batch: d.batch,
                episode_number: wanted,
            },
            fresh,
        };
        if let Some(c) = d.inspect_cancel.take() {
            c.cancel();
        }
        d.wanted_episode = wanted;
        d.inspected.clear();
        d.inspect_rate_limited = false;
        d.inspect_running = false;
        d.inspect_pause_next = false;
        d.results_scroll = ScrollHandle::new();
        d.loading = true;
        d.error = None;
        d.generation += 1;
        let generation = d.generation;
        let svc = self.state.read(cx).services.torrents.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move {
            let found = svc.search_torrents(req).await?;
            let labels = labels(&found.torrents);
            Ok::<_, String>((found, labels))
        });
        cx.spawn(async move |this, cx| {
            let r: Result<(SearchResponse, Vec<String>), String> = match task.await {
                Ok(r) => r,
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                let Some(d) = this.ui.find.as_mut() else {
                    return;
                };
                if d.generation != generation {
                    return;
                }
                d.loading = false;
                let mut kick_inspect = false;
                match r {
                    Ok((resp, labels)) => {
                        d.stale = resp.stale;
                        d.searched = resp.query;
                        d.broadened = resp.broadened;
                        d.results = resp.torrents;
                        d.labels = labels;
                        kick_inspect = !d.results.is_empty();
                    }
                    Err(e) => {
                        d.broadened = false;
                        d.results.clear();
                        d.error = Some(e);
                    }
                }
                if kick_inspect {
                    this.inspect_visible_find_results(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Inspect `.torrent` file lists for currently visible rows that need it (up to
    /// `INSPECT_CONCURRENCY` at a time, paused between HTTP batches, stopped on 429, cancelled
    /// on close or new search).
    fn inspect_visible_find_results(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.ui.find.as_mut() else {
            return;
        };
        if d.loading || d.inspect_running || d.inspect_rate_limited || d.results.is_empty() {
            return;
        }
        let visible = visible_row_range(d);
        let mut batch: Vec<(String, String, String)> = Vec::with_capacity(INSPECT_CONCURRENCY);
        for p in &d.results[visible] {
            if batch.len() >= INSPECT_CONCURRENCY {
                break;
            }
            if !p.needs_file_inspection() {
                continue;
            }
            let key = selection_key(&p.torrent);
            if d.inspected.contains(&key) {
                continue;
            }
            d.inspected.insert(key.clone());
            batch.push((
                key,
                p.torrent.info_hash.clone(),
                p.torrent.item.link.clone(),
            ));
        }
        if batch.is_empty() {
            return;
        }
        d.inspect_running = true;
        let generation = d.generation;
        let media_id = d.media_id;
        let wanted = d.wanted_episode;
        let pause_first = d.inspect_pause_next;
        let cancel_handle = d.inspect_cancel.get_or_insert_with(InspectCancel::new);
        let cancel_notify = cancel_handle.notify.clone();
        let cancel_flag = cancel_handle.cancelled.clone();
        let svc = self.state.read(cx).services.torrents.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move {
            svc.inspect_torrent_batch(media_id, batch, pause_first, cancel_notify, cancel_flag)
                .await
        });
        cx.spawn(async move |this, cx| {
            let Ok(outcomes) = task.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let Some(d) = this.ui.find.as_mut() else {
                    return;
                };
                if d.generation != generation {
                    return;
                }
                d.inspect_running = false;
                let mut any_http = false;
                for (key, outcome) in outcomes {
                    match outcome {
                        InspectOutcome::Resolved {
                            episodes,
                            video_count,
                            from_cache,
                        } => {
                            if !from_cache {
                                any_http = true;
                            }
                            for p in &mut d.results {
                                if selection_key(&p.torrent) == key {
                                    p.apply_file_episodes(episodes.clone(), video_count, wanted);
                                }
                            }
                            for p in &mut d.selected {
                                if selection_key(&p.torrent) == key {
                                    p.apply_file_episodes(episodes.clone(), video_count, wanted);
                                }
                            }
                        }
                        InspectOutcome::RateLimited => {
                            d.inspect_rate_limited = true;
                        }
                        InspectOutcome::Skipped => {}
                    }
                }
                d.inspect_pause_next = any_http;
                if !d.inspect_rate_limited {
                    this.inspect_visible_find_results(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn find_download(&mut self, allow_replace: bool, cx: &mut Context<Self>) {
        let Some(d) = self.ui.find.as_ref() else {
            return;
        };
        let torrents: Vec<TorrentPreview> = {
            let state = self.state.read(cx);
            d.selected
                .iter()
                .filter(|p| state.release_row_state(&p.torrent).is_none())
                .cloned()
                .collect()
        };
        if torrents.is_empty() {
            if let Some(d) = self.ui.find.as_mut() {
                d.selected.clear();
                d.selection_open = false;
                d.files = None;
            }
            cx.notify();
            return;
        }
        let dest = read_input(&d.destination, cx);
        let smart =
            d.smart_select && torrents.len() == 1 && can_smart_select_torrent(d, &torrents[0]);
        let files_view = d
            .files
            .as_ref()
            .filter(|f| torrents.len() == 1 && f.key == selection_key(&torrents[0].torrent));
        let deselect = files_view
            .map(|f| f.unchecked.clone())
            .filter(|u| !u.is_empty());
        let (selection, chosen_episodes) = if smart {
            (
                Some(FileSelection::Episodes(missing_episodes_for_torrent(
                    d,
                    &torrents[0],
                ))),
                None,
            )
        } else if let Some(u) = deselect {
            let eps = files_view.map(FilesView::chosen_episodes);
            (Some(FileSelection::Deselect(u)), eps)
        } else {
            (None, None)
        };
        let media = d.media_id;
        let add_to_list = d.add_to_list && !d.in_list;
        let result = self.state.update(cx, |s, cx| {
            let svc = &s.services.torrents;
            let res = svc.download_results_checked(
                &torrents,
                Some(media),
                (!dest.is_empty()).then(|| PathBuf::from(dest)),
                selection,
                chosen_episodes,
                add_to_list,
                allow_replace,
            );
            s.torrent.downloads = svc.downloads();
            s.torrent.version += 1;
            cx.notify();
            res
        });
        match result {
            DownloadResult::NeedsConfirmReplace => {
                // A download started in the meantime: stay open, drop any newly-active rows from
                // the selection, and let the updated "Replace" button confirm.
                let state = self.state.read(cx);
                let active: Vec<String> = d
                    .selected
                    .iter()
                    .filter(|p| state.release_row_state(&p.torrent).is_some())
                    .map(|p| selection_key(&p.torrent))
                    .collect();
                if let Some(d) = self.ui.find.as_mut() {
                    d.selected
                        .retain(|p| !active.contains(&selection_key(&p.torrent)));
                    if d.selected.len() != 1 {
                        d.files = None;
                    }
                    if d.selected.is_empty() {
                        d.selection_open = false;
                    }
                }
                cx.notify();
            }
            DownloadResult::Queued(n) => {
                self.flash_held(n, cx);
                self.ui.find = None;
                cx.notify();
            }
            DownloadResult::AlreadyActive => {
                self.ui.find = None;
                cx.notify();
            }
        }
    }

    pub(super) fn render_find_drawer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).clone();
        let d = self.ui.find.as_ref()?;
        let sources = self.search_sources(cx);
        let on_disk = self.state.read(cx).owned_episodes(d.media_id);
        let open = self.ui.open.as_deref();
        let viewport = window.viewport_size();
        // Sections split by hairlines (design: header, search, footer), not boxes in boxes.
        let card = dialog_card(&theme)
            .w(px(720.0))
            .h(viewport.height - px(96.0))
            .max_h(px(760.0))
            .p_0()
            .gap_0()
            .id("find-card")
            .child(drawer_header(&theme, d, cx))
            .child(
                section(&theme)
                    .flex_1()
                    .min_h_0()
                    .py(px(layout::SPACE_LG))
                    .child(query_row(&theme, d, &sources, open, cx))
                    .child(filter_row(&theme, d, &sources, cx))
                    .child(results_well(&theme, d, &sources, &on_disk, &self.state, cx)),
            )
            .child(
                section(&theme)
                    .pt(px(layout::SPACE_MD))
                    .pb(px(layout::SPACE_LG))
                    .child(download_options(&theme, d, cx))
                    .child(drawer_actions(&theme, d, &self.state, cx)),
            );
        Some(modal_dismissable(
            "find-modal",
            viewport,
            div().child(card),
            cx.listener(|this, _, _, cx| {
                this.ui.find = None;
                cx.notify();
            }),
        ))
    }

    /// The feed sources that can be searched.
    fn search_sources(&self, cx: &gpui::App) -> Vec<SearchSource> {
        self.state
            .read(cx)
            .torrent
            .sources
            .iter()
            .filter_map(|s| {
                let p = provider_settings(&s.id, s.search_url.is_some());
                p.can_search.then(|| SearchSource {
                    id: s.id.clone(),
                    name: s.name.clone().into(),
                    smart: p.can_smart_search,
                })
            })
            .collect()
    }
}

/// A source the drawer can search.
struct SearchSource {
    id: String,
    name: SharedString,
    /// It supports Smart search.
    smart: bool,
}

/// The name of the drawer's provider.
fn provider_name(d: &FindDrawer, sources: &[SearchSource]) -> SharedString {
    if d.provider == ALL_PROVIDERS {
        "All providers".into()
    } else {
        sources
            .iter()
            .find(|s| s.id == d.provider)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| d.provider.clone().into())
    }
}

/// Header: title (the anime muted) and close.
fn drawer_header(theme: &Theme, d: &FindDrawer, cx: &mut Context<TorrentsPage>) -> gpui::Div {
    div()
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
                .child(dialog_title(theme, "Find torrents").flex_none())
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(ui_size(layout::TEXT_TITLE))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_muted)
                        .child(cut_text(format!("· {}", d.title)).tip(d.title.clone())),
                ),
        )
        .child(
            icon_button(theme, Icon::Close, true)
                .size(px(28.0))
                .border_1()
                .border_color(theme.border)
                .id("find-close")
                .tooltip(text_tooltip("Close (Esc)"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ui.find = None;
                    cx.notify();
                })),
        )
}

/// Search row: the query with the provider fused on its right, then Search.
fn query_row(
    theme: &Theme,
    d: &FindDrawer,
    sources: &[SearchSource],
    open: Option<&str>,
    cx: &mut Context<TorrentsPage>,
) -> gpui::Div {
    let provider_open = !sources.is_empty() && open == Some("find-provider");
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout::SPACE_SM))
        .child(
            field_frame(theme)
                .when(provider_open, |el| el.rounded_br(px(0.0)))
                .child(field_input(theme, &d.query, layout::TEXT_FIELD))
                .child(provider_select(theme, d, sources, open, cx)),
        )
        .child(
            sized(btn_primary(theme, "Search"))
                .id("find-search")
                .on_click(cx.listener(|this, _, _, cx| this.run_find(false, cx))),
        )
}

/// The provider select in the query field.
fn provider_select(
    theme: &Theme,
    d: &FindDrawer,
    sources: &[SearchSource],
    open: Option<&str>,
    cx: &mut Context<TorrentsPage>,
) -> AnyElement {
    if sources.is_empty() {
        // An empty menu reads as broken; name the state instead (#103 item 1).
        return div()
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
            .into_any_element();
    }
    let mut options: Vec<(String, SharedString)> = sources
        .iter()
        .map(|s| (s.id.clone(), s.name.clone()))
        .collect();
    if sources.len() > 1 {
        options.push((ALL_PROVIDERS.to_string(), "All providers".into()));
    }
    let smart_ids: Vec<String> = sources
        .iter()
        .filter(|s| s.smart)
        .map(|s| s.id.clone())
        .collect();
    select_box_with(
        theme,
        open,
        "find-provider",
        150.0,
        &d.provider,
        options,
        move |this: &mut TorrentsPage, v, _, cx| {
            let smart = if v == ALL_PROVIDERS {
                !smart_ids.is_empty()
            } else {
                smart_ids.contains(&v)
            };
            if let Some(d) = this.ui.find.as_mut() {
                d.provider = v;
                d.smart = smart;
            }
            this.run_find(false, cx);
        },
        provider_segment,
        // The field is CONTROL_H tall with a 1 px border: the trigger fills its inside.
        MenuAnchor::Attached(CONTROL_H - 2.0),
        cx,
    )
}

/// A labelled switch that changes the drawer and searches again.
fn find_switch(
    theme: &Theme,
    key: &'static str,
    label: &str,
    on: bool,
    enabled: bool,
    f: fn(&mut FindDrawer),
    cx: &mut Context<TorrentsPage>,
) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .when(!enabled, |el| el.opacity(0.4))
        .child(
            toggle_switch(theme, key, on)
                .id(ElementId::from(SharedString::from(format!("{key}-sw"))))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !enabled {
                        return;
                    }
                    if let Some(d) = this.ui.find.as_mut() {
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
}

/// The Smart search switch, disabled when the provider cannot do it.
fn smart_switch(
    theme: &Theme,
    d: &FindDrawer,
    sources: &[SearchSource],
    cx: &mut Context<TorrentsPage>,
) -> AnyElement {
    let all = d.provider == ALL_PROVIDERS;
    let can_smart = sources
        .iter()
        .any(|s| s.smart && (all || s.id == d.provider));
    let smart_el = find_switch(
        theme,
        "find-smart",
        "Smart search",
        d.smart,
        can_smart,
        |d| d.smart = !d.smart,
        cx,
    );
    if can_smart {
        smart_el.into_any_element()
    } else {
        div()
            .id("find-smart-tip")
            .tooltip(text_tooltip("This provider does not support smart search."))
            .child(smart_el)
            .into_any_element()
    }
}

/// Episode stepper: ‹ n ›, Up/Down while the field has focus. The capture handlers
/// run before the input's own (single-line, no-op) MoveUp/MoveDown.
fn episode_stepper(theme: &Theme, d: &FindDrawer, cx: &mut Context<TorrentsPage>) -> gpui::Div {
    let ep: u32 = d.episode.read(cx).value().trim().parse().unwrap_or(0);
    let can_down = ep > 1;
    let can_up = d.episode_max.is_none_or(|m| ep < m);
    let step_btn = |id: &'static str, glyph: Icon, enabled: bool, delta: i64| {
        icon_button(theme, glyph, enabled)
            .w(px(28.0))
            .h_full()
            .id(id)
            .when(enabled, |el| {
                el.on_click(
                    cx.listener(move |this, _, window, cx| this.step_episode(delta, window, cx)),
                )
            })
    };
    field_frame(theme)
        .flex_none()
        .w(px(96.0))
        // Matches the Episode/Batch segmented control beside it (#348).
        .h(ui_size(layout::CONTROL_H))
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
            field_input(theme, &d.episode, layout::TEXT_BODY)
                .px_0()
                .justify_center()
                .font_weight(gpui::FontWeight::SEMIBOLD),
        )
        .child(step_btn("find-ep-up", Icon::ChevronRight, can_up, 1))
}

/// Filter row: smart search, then Episode (with its stepper) or Batch. Movies and
/// single episodes have neither.
fn filter_row(
    theme: &Theme,
    d: &FindDrawer,
    sources: &[SearchSource],
    cx: &mut Context<TorrentsPage>,
) -> gpui::Div {
    div()
        .mt(px(layout::SPACE_MD))
        // Keep the row height steady when Episode/Batch appears or hides (#348).
        .min_h(ui_size(layout::CONTROL_H))
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .child(smart_switch(theme, d, sources, cx))
        .when(d.smart && !d.is_movie, |el| {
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
                    .child(search_mode(theme, d, cx))
                    .when(!d.batch, |el| el.child(episode_stepper(theme, d, cx))),
            )
        })
}

/// Episode | Batch is one choice (#103 item 5).
fn search_mode(theme: &Theme, d: &FindDrawer, cx: &mut Context<TorrentsPage>) -> AnyElement {
    crate::pages::settings::segmented(
        theme,
        "find-mode",
        &[(false, "Episode"), (true, "Batch")],
        d.batch,
        |this: &mut TorrentsPage, batch, cx| {
            if let Some(d) = this.ui.find.as_mut() {
                d.batch = batch;
            }
            this.run_find(false, cx);
        },
        cx,
    )
}

/// Results well: status and refresh on top, the list fills the remaining height.
fn results_well(
    theme: &Theme,
    d: &FindDrawer,
    sources: &[SearchSource],
    on_disk: &[u32],
    state: &Entity<AppState>,
    cx: &mut Context<TorrentsPage>,
) -> gpui::Div {
    let selected_keys: Vec<String> = d
        .selected
        .iter()
        .map(|p| selection_key(&p.torrent))
        .collect();
    let row_info: Vec<(Option<RowDownloadState>, bool)> = {
        let app = state.read(cx);
        d.results
            .iter()
            .map(|p| {
                let st = app.release_row_state(&p.torrent);
                (st, app.is_starred(d.media_id, &p.torrent))
            })
            .collect()
    };
    let media_id = d.media_id;
    let reserve_confirmed = d
        .results
        .iter()
        .any(|p| p.torrent.confirmed || p.needs_file_inspection());
    let results = div()
        .flex()
        .flex_col()
        .children(d.results.iter().zip(row_info).enumerate().map(
            |(i, (p, (dl_state, starred)))| {
                let on = dl_state.is_none() && selected_keys.contains(&selection_key(&p.torrent));
                result_row(
                    theme,
                    media_id,
                    i,
                    p,
                    on,
                    d.labels.get(i).cloned().unwrap_or_default(),
                    starred,
                    p.all_in(on_disk),
                    reserve_confirmed,
                    dl_state.as_ref(),
                    cx,
                )
            },
        ));
    let empty = (!d.loading && d.error.is_none() && d.results.is_empty())
        .then(|| no_results(theme, d, sources, cx));
    div()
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
        .child(well_header(theme, d, &provider_name(d, sources), cx))
        .child(
            div()
                .id("find-results")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&d.results_scroll)
                .on_scroll_wheel(cx.listener(|this, _, _, cx| {
                    this.inspect_visible_find_results(cx);
                }))
                .children(empty)
                .child(results),
        )
}

/// The results' status line and the refresh button.
fn well_header(
    theme: &Theme,
    d: &FindDrawer,
    provider_name: &str,
    cx: &mut Context<TorrentsPage>,
) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .pl(px(12.0))
        .pr(px(8.0))
        .py(px(6.0))
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(search_status(theme, d, provider_name)),
        )
        .child(
            icon_button(theme, Icon::Sync, true)
                .id("find-refresh")
                .tooltip(text_tooltip("Refresh results"))
                .on_click(cx.listener(|this, _, _, cx| this.run_find(true, cx))),
        )
}

/// What the last search gave: searching, an error, offline or the number of results.
fn search_status(theme: &Theme, d: &FindDrawer, provider_name: &str) -> AnyElement {
    if d.loading {
        caption(theme, "Searching\u{2026}").into_any_element()
    } else if let Some(e) = &d.error {
        notice_chip(theme, true, e.clone()).into_any_element()
    } else if d.results.is_empty() {
        caption(theme, format!("No results · {provider_name}")).into_any_element()
    } else if d.stale {
        // Offline is a normal state: grey, not the red chip (redesign).
        quiet_label(theme, Icon::Cloud, "Offline · cached results").into_any_element()
    } else if d.broadened {
        // The smart query matched nothing, so the service ran the plain title search.
        let n = d.results.len();
        let word = if n == 1 { "torrent" } else { "torrents" };
        caption(
            theme,
            format!("Broader results \u{b7} {n} {word} \u{b7} {provider_name}"),
        )
        .into_any_element()
    } else {
        let n = d.results.len();
        let word = if n == 1 { "torrent" } else { "torrents" };
        caption(theme, format!("{n} {word} · {provider_name}")).into_any_element()
    }
}

/// One result: checkbox, star, name, group, quality and what differs, size, seeds and state (shared with the
/// Releases card). `have`: every episode in it is on disk already, so it is dimmed. `dl_state`:
/// this release is already downloading, waiting, on hold, or failed — it shows its state and
/// cannot be ticked.
#[allow(clippy::too_many_arguments)]
fn result_row(
    theme: &Theme,
    media_id: AnimeId,
    i: usize,
    p: &TorrentPreview,
    on: bool,
    label: String,
    starred: bool,
    have: bool,
    reserve_confirmed: bool,
    dl_state: Option<&RowDownloadState>,
    cx: &mut Context<TorrentsPage>,
) -> gpui::Stateful<gpui::Div> {
    let t = &p.torrent;
    let pick = p.clone();
    let date = t.date.get(..10).unwrap_or(&t.date).to_string();
    let locked = dl_state.is_some();
    let star = can_star(t).then(|| {
        let t = t.clone();
        star_button(theme, starred)
            .size(px(28.0))
            .id(("find-star", i))
            .tooltip(text_tooltip(PREFER_HINT))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.state
                    .update(cx, |s, cx| s.toggle_star(media_id, &t, cx));
                cx.notify();
            }))
    });
    let mut sub = div()
        .flex()
        .flex_row()
        .items_baseline()
        .gap(px(layout::SPACE_XS_SM))
        .text_size(ui_size(layout::TEXT_SMALL));
    let has_meta = !t.release_group.is_empty() || !t.resolution.is_empty();
    if !t.release_group.is_empty() {
        sub = sub.child(
            div()
                .min_w_0()
                .truncate()
                .text_color(theme.text_muted)
                .child(cut_text(t.release_group.clone())),
        );
    }
    sub = sub.children(release_facts(theme, t, label));
    if let Some(date_label) = subtitle_date(has_meta, &date) {
        sub = sub.child(
            div()
                .flex_none()
                .text_color(theme.text_faint)
                .child(date_label),
        );
    }
    let row = div()
        .id(ElementId::from(SharedString::from(format!("find-r-{i}"))))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout::SPACE_SM_MD))
        .px(px(layout::SPACE_MD))
        .py(px(9.0))
        .border_b_1()
        .border_color(theme.border)
        .when(!locked, |el| {
            el.cursor_pointer()
                .when(on, |el| el.bg(theme.selected_bg()))
                .when(!on, |el| el.hover(|s| s.bg(wash(0.03))))
        })
        .child(
            div()
                .when(locked, |el| el.opacity(0.35))
                .child(checkbox(theme, on)),
        )
        .child(div().flex_none().size(px(28.0)).children(star))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .when(have, |el| el.opacity(0.5))
                .child(
                    div()
                        .truncate()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .child(cut_text(t.name.clone())),
                )
                .child(sub),
        )
        .child(result_badges(theme, i, p, reserve_confirmed).when(have, |el| el.opacity(0.5)))
        .child(
            div()
                .w(px(64.0))
                .flex_none()
                .flex()
                .justify_end()
                .when(have, |el| el.opacity(0.5))
                .child(release_size(theme, t.formatted_size.clone())),
        )
        .child(release_seeds(theme, ("find-seeds", i), t.seeders).when(have, |el| el.opacity(0.5)))
        .children(dl_state.map(|st| row_state_label(theme, st)));
    if locked {
        row
    } else {
        row.on_click(cx.listener(move |this, _, _, cx| {
            if let Some(d) = this.ui.find.as_mut() {
                toggle_selected(&mut d.selected, &pick);
                // The file list belongs to a single selected torrent.
                if d.selected.len() != 1 {
                    d.files = None;
                }
            }
            cx.notify();
        }))
    }
}

/// Date part of a result row's subtitle: prefixed with a middle dot only when group or quality
/// precedes it.
fn subtitle_date(has_meta: bool, date: &str) -> Option<String> {
    if date.is_empty() {
        None
    } else if has_meta {
        Some(format!("\u{b7} {date}"))
    } else {
        Some(date.to_string())
    }
}

/// Best release, confirmed and episode/batch badge of a result (quality sits beside the group).
/// Fixed-width slots keep row text steady when file-list episodes arrive.
fn result_badges(
    theme: &Theme,
    i: usize,
    p: &TorrentPreview,
    reserve_confirmed: bool,
) -> gpui::Div {
    let t = &p.torrent;
    let ep_label = format_episodes(&p.badge_episodes());
    let mut badges = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout::SPACE_XS))
        .flex_none();
    if t.is_best_release {
        badges = badges.child(
            badge_success(theme, "Best")
                .id(("find-best", i))
                .tooltip(text_tooltip("Preferred release")),
        );
    }
    if reserve_confirmed {
        badges = badges.child(
            div()
                .w(px(74.0))
                .flex_none()
                .flex()
                .flex_row()
                .justify_end()
                .children(t.confirmed.then(|| badge_accent(theme, "Confirmed"))),
        );
    } else if t.confirmed {
        badges = badges.child(badge_accent(theme, "Confirmed"));
    }
    let ep_slot = div()
        .w(px(92.0))
        .flex_none()
        .flex()
        .flex_row()
        .justify_end()
        .children(if let Some(label) = ep_label {
            Some(badge(theme, label).font_features(tabular()))
        } else if t.is_batch {
            Some(badge_accent(theme, "Batch"))
        } else {
            None
        });
    badges.child(ep_slot)
}

/// The empty state says what was searched and what to try next (issue #50).
fn no_results(
    theme: &Theme,
    d: &FindDrawer,
    sources: &[SearchSource],
    cx: &gpui::App,
) -> gpui::Div {
    let typed = custom_query(d, cx);
    let what = if !typed.is_empty() {
        "No results".to_string()
    } else if d.smart && d.batch {
        "No batches found".to_string()
    } else if d.smart && !d.is_movie {
        format!(
            "No results for episode {}",
            d.episode.read(cx).value().trim()
        )
    } else {
        "No results for this title".to_string()
    };
    // "All providers" is only offered with more than one search provider (review).
    let all = d.provider == ALL_PROVIDERS || sources.len() < 2;
    // A broadened search already ran the plain search: turning Smart search off won't help.
    let smart = d.smart && !d.broadened;
    let hint = empty_hint(smart, d.batch, all);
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
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .child(SharedString::from(searched)),
        )
        .when(!hint.is_empty(), |el| {
            el.child(caption(theme, SharedString::new_static(hint)))
        })
}

/// What to try when a search found nothing.
fn empty_hint(smart: bool, batch: bool, all: bool) -> &'static str {
    match (smart, batch, all) {
        (true, true, false) => {
            "Try Episode instead of Batch, turn Smart search off, or pick \"All providers\"."
        }
        (true, true, true) => "Try Episode instead of Batch, or turn Smart search off.",
        (true, false, false) => "Try turning Smart search off, or pick \"All providers\".",
        (true, false, true) => "Try turning Smart search off.",
        (false, _, false) => "Try \"All providers\".",
        (false, _, true) => "",
    }
}

/// Rows currently visible inside `find-results`, for lazy `.torrent` file inspection.
fn visible_row_range(d: &FindDrawer) -> Range<usize> {
    let len = d.results.len();
    if len == 0 {
        return 0..0;
    }
    let vp_h = f32::from(d.results_scroll.bounds().size.height);
    let view_h = if vp_h > 0.0 { vp_h } else { 420.0 };
    let top = (-f32::from(d.results_scroll.offset().y)).max(0.0);
    let first = (top / RESULT_ROW_H).floor() as usize;
    let count = ((view_h / RESULT_ROW_H).ceil() as usize).max(1) + 1;
    first.min(len)..(first + count).min(len)
}

/// Missing episodes covered by `p` (intersected with `p.episodes` once the file list is known).
fn missing_episodes_for_torrent(d: &FindDrawer, p: &TorrentPreview) -> Vec<u32> {
    if p.episodes.is_empty() {
        return d.info.episodes_to_download.clone();
    }
    d.info
        .episodes_to_download
        .iter()
        .copied()
        .filter(|ep| p.episodes.contains(ep))
        .collect()
}

/// Whether "Select missing episodes only" applies to the single selected torrent `p`.
fn can_smart_select_torrent(d: &FindDrawer, p: &TorrentPreview) -> bool {
    if !p.torrent.is_batch || d.is_movie || !d.info.can_batch {
        return false;
    }
    let missing = missing_episodes_for_torrent(d, p);
    if missing.is_empty() {
        return false;
    }
    if !p.episodes.is_empty() {
        missing.len() < p.episodes.len()
    } else {
        !d.info.batch_all
    }
}

/// Download footer (14.6): the selection, the destination, and the options that apply to it.
fn download_options(theme: &Theme, d: &FindDrawer, cx: &mut Context<TorrentsPage>) -> gpui::Div {
    let single_p = (d.selected.len() == 1).then(|| &d.selected[0]);
    let single = single_p.map(|p| &p.torrent);
    let can_smart_select = single_p.is_some_and(|p| can_smart_select_torrent(d, p));
    // "Select files..." (14.6): API clients, one torrent, no smart select.
    let can_pick_files = d.api_client
        && !(can_smart_select && d.smart_select)
        && single.is_some_and(|t| !t.item.link.is_empty() && !t.item.link.starts_with("magnet:"));
    let files_view = d
        .files
        .as_ref()
        .filter(|f| single.is_some_and(|t| f.key == selection_key(t)))
        .map(|f| files_box(theme, f, cx));
    div()
        .flex()
        .flex_col()
        .gap(px(layout::SPACE_SM))
        .children((!d.selected.is_empty()).then(|| selection_bar(theme, d, cx)))
        .child(destination_row(theme, d, cx))
        .when(can_smart_select, |el| {
            el.child(find_switch(
                theme,
                "find-smart-select",
                "Select missing episodes only",
                d.smart_select,
                true,
                |d| d.smart_select = !d.smart_select,
                cx,
            ))
        })
        .when(can_pick_files && files_view.is_none(), |el| {
            el.child(
                div().flex().flex_row().child(
                    btn_ghost(theme, SharedString::new_static("Select files"))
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
                    .child(checkbox(theme, d.add_to_list))
                    .child(caption(
                        theme,
                        SharedString::new_static("Add to list (Planning)"),
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(d) = this.ui.find.as_mut() {
                            d.add_to_list = !d.add_to_list;
                        }
                        cx.notify();
                    })),
            )
        })
}

/// The files of the single selected torrent, to pick from.
fn files_box(theme: &Theme, f: &FilesView, cx: &mut Context<TorrentsPage>) -> gpui::Div {
    let body: AnyElement = if f.loading {
        caption(theme, SharedString::new_static("Loading files\u{2026}")).into_any_element()
    } else {
        match &f.files {
            // The link can be dead while the magnet works: it downloads all the same.
            Err(_) => caption(theme, SharedString::new_static("No file list")).into_any_element(),
            Ok(files) => {
                let total = files.len();
                let kept = total - f.unchecked.len().min(total);
                let word = if total == 1 { "file" } else { "files" };
                div()
                    .flex()
                    .flex_col()
                    .child(caption(theme, format!("{kept} of {total} {word} selected")))
                    .child(
                        div()
                            .id("find-files")
                            .max_h(px(180.0))
                            .overflow_y_scroll()
                            .children(files.iter().map(|file| file_row(theme, f, file, cx))),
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
}

/// One file with its checkbox and size.
fn file_row(
    theme: &Theme,
    f: &FilesView,
    file: &TorrentFileEntry,
    cx: &mut Context<TorrentsPage>,
) -> gpui::Stateful<gpui::Div> {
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
        .child(checkbox(theme, on))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(ui_size(layout::TEXT_SMALL))
                .child(cut_text(file.path.clone())),
        )
        .child(caption(theme, seiton_torrent::util::format_size(file.size)))
        .on_click(cx.listener(move |this, _, _, cx| {
            if let Some(f) = this.ui.find.as_mut().and_then(|d| d.files.as_mut()) {
                if let Some(p) = f.unchecked.iter().position(|x| *x == idx) {
                    f.unchecked.remove(p);
                } else {
                    f.unchecked.push(idx);
                }
            }
            cx.notify();
        }))
}

/// A text link in the selection bar.
fn selection_link(
    theme: &Theme,
    id: &'static str,
    label: &'static str,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .cursor_pointer()
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.accent)
        .hover(|s| s.opacity(0.8))
        .child(label)
}

/// What is selected (#103 item 4): selections from earlier searches are not on screen,
/// so they can be listed, removed one by one or cleared.
fn selection_bar(theme: &Theme, d: &FindDrawer, cx: &mut Context<TorrentsPage>) -> gpui::Div {
    let result_keys: Vec<String> = d
        .results
        .iter()
        .map(|p| selection_key(&p.torrent))
        .collect();
    let off_screen = d
        .selected
        .iter()
        .filter(|p| !result_keys.contains(&selection_key(&p.torrent)))
        .count();
    let summary = match (d.selected.len(), off_screen) {
        (1, 0) => "1 selected".to_string(),
        (n, 0) => format!("{n} selected"),
        (n, o) => format!("{n} selected · {o} from earlier searches"),
    };
    let bar = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout::SPACE_MD))
        .child(caption(theme, summary))
        .child(
            selection_link(
                theme,
                "find-sel-show",
                if d.selection_open { "Hide" } else { "Show" },
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(d) = this.ui.find.as_mut() {
                    d.selection_open = !d.selection_open;
                }
                cx.notify();
            })),
        )
        .child(
            selection_link(theme, "find-sel-clear", "Clear").on_click(cx.listener(
                |this, _, _, cx| {
                    if let Some(d) = this.ui.find.as_mut() {
                        d.selected.clear();
                        d.selection_open = false;
                        d.files = None;
                    }
                    cx.notify();
                },
            )),
        );
    let list = d.selection_open.then(|| {
        div()
            .id("find-sel-list")
            .max_h(px(96.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .rounded(px(layout::CONTROL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .children(
                d.selected
                    .iter()
                    .enumerate()
                    .map(|(i, p)| selected_row(theme, i, p, cx)),
            )
    });
    div()
        .flex()
        .flex_col()
        .gap(px(layout::SPACE_XS))
        .child(bar)
        .children(list)
}

/// A selected torrent with its remove button.
fn selected_row(
    theme: &Theme,
    i: usize,
    p: &TorrentPreview,
    cx: &mut Context<TorrentsPage>,
) -> gpui::Stateful<gpui::Div> {
    let t = &p.torrent;
    let pick = p.clone();
    div()
        .id(("find-sel", i))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .py(px(4.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(ui_size(layout::TEXT_SMALL))
                .child(cut_text(t.name.clone())),
        )
        .child(caption(theme, t.formatted_size.clone()))
        .child(
            icon_button(theme, Icon::Close, true)
                .size(px(20.0))
                .id(ElementId::from(SharedString::from(format!(
                    "find-sel-x-{i}"
                ))))
                .tooltip(text_tooltip("Remove"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(d) = this.ui.find.as_mut() {
                        toggle_selected(&mut d.selected, &pick);
                        if d.selected.len() != 1 {
                            d.files = None;
                        }
                        if d.selected.is_empty() {
                            d.selection_open = false;
                        }
                    }
                    cx.notify();
                })),
        )
}

/// Destination with a folder picker.
fn destination_row(theme: &Theme, d: &FindDrawer, cx: &mut Context<TorrentsPage>) -> gpui::Div {
    let dest_e = d.destination.clone();
    div()
        .flex()
        .flex_col()
        .gap(px(layout::SPACE_XS))
        .child(caption(theme, SharedString::new_static("Save to")))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout::SPACE_SM))
                .child(field_frame(theme).child(field_input(
                    theme,
                    &d.destination,
                    layout::TEXT_BODY,
                )))
                .child(
                    icon_button(theme, Icon::Folder, true)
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
                                prompt: Some("Save to".into()),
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
        )
}

/// Build the candidates corresponding to `selected` (matching `find_download`'s episode logic).
fn selected_candidates(d: &FindDrawer, selected: &[&TorrentPreview]) -> Vec<CandidateDownload> {
    let smart = d.smart_select && selected.len() == 1 && can_smart_select_torrent(d, selected[0]);
    let files_view = d
        .files
        .as_ref()
        .filter(|f| selected.len() == 1 && f.key == selection_key(&selected[0].torrent));
    let deselect = files_view.is_some_and(|f| !f.unchecked.is_empty());
    selected
        .iter()
        .map(|p| {
            let episodes = if smart {
                missing_episodes_for_torrent(d, p)
            } else if deselect {
                files_view
                    .map(FilesView::chosen_episodes)
                    .unwrap_or_default()
            } else {
                p.known_episodes()
            };
            CandidateDownload {
                media_id: Some(d.media_id),
                episodes,
                info_hash: crate::episode_downloads::provider_torrent_hash(&p.torrent),
                link: p.torrent.item.link.clone(),
            }
        })
        .collect()
}

/// Actions: the one link that leaves the drawer, and the primary download. #284: when
/// the row does not fit it wraps button by button (buttons never shrink, see
/// `base_button`); the spacer fills the first line and `justify_end` keeps the wrapped
/// buttons (Download last) on the right edge. `gap` also spaces the wrapped lines.
fn drawer_actions(
    theme: &Theme,
    d: &FindDrawer,
    state: &Entity<AppState>,
    cx: &mut Context<TorrentsPage>,
) -> gpui::Div {
    let (n, would_replace) = {
        let app = state.read(cx);
        let active_selected: Vec<&TorrentPreview> = d
            .selected
            .iter()
            .filter(|p| app.release_row_state(&p.torrent).is_none())
            .collect();
        let candidates = selected_candidates(d, &active_selected);
        let replaces =
            !candidates.is_empty() && app.selection_would_replace(d.media_id, &candidates);
        (active_selected.len(), replaces)
    };
    let label = if would_replace {
        match n {
            1 => "Replace".to_string(),
            n => format!("Replace {n} torrents"),
        }
    } else {
        match n {
            0 => "Download".to_string(),
            1 => "Download 1 torrent".to_string(),
            n => format!("Download {n} torrents"),
        }
    };
    div()
        .mt(px(layout::SPACE_MD))
        .flex()
        .flex_row()
        .flex_wrap()
        .justify_end()
        .items_center()
        .gap(px(layout::SPACE_SM))
        .child(div().flex_1())
        .child(
            sized(btn_primary_enabled(theme, label, n > 0))
                .id("find-download")
                .on_click(cx.listener(move |this, _, _, cx| this.find_download(would_replace, cx))),
        )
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
    fn initial_provider_does_not_replace_a_deleted_source() {
        assert_eq!(initial_provider("gone", &ids(&["nyaa", "animetosho"])), "");
        assert_eq!(initial_provider("", &ids(&["nyaa"])), "nyaa");
        // "All providers" is not offered with a single provider.
        assert_eq!(initial_provider(ALL_PROVIDERS, &ids(&["nyaa"])), "nyaa");
    }

    #[test]
    fn initial_provider_is_empty_without_providers() {
        assert_eq!(initial_provider("nyaa", &[]), "");
        assert_eq!(initial_provider(ALL_PROVIDERS, &[]), "");
    }

    fn result(hash: &str, key: &str, link: &str) -> TorrentPreview {
        let mut t = ProviderTorrent {
            info_hash: hash.into(),
            ..Default::default()
        };
        t.item.key = key.into();
        t.item.link = link.into();
        TorrentPreview {
            torrent: t,
            episode: None,
            range: None,
            episodes: Vec::new(),
        }
    }

    #[test]
    fn selection_key_prefers_the_hash_then_the_item_key_then_the_link() {
        // The same torrent from two providers matches on its hash, whatever the case.
        assert_eq!(
            selection_key(&result("ABC", "nyaa-1", "a").torrent),
            selection_key(&result("abc", "tosho-9", "b").torrent)
        );
        assert_eq!(selection_key(&result("", "k", "a").torrent), "k:k");
        assert_eq!(selection_key(&result("", "", "a").torrent), "l:a");
    }

    #[test]
    fn selection_survives_new_searches() {
        let mut selected = Vec::new();
        // Episode 1's search: pick one result.
        toggle_selected(&mut selected, &result("e1", "", ""));
        // Episode 2's search returns new previews of other torrents: pick one.
        toggle_selected(&mut selected, &result("e2", "", ""));
        assert_eq!(selected.len(), 2);
        // A later search returns episode 1 again (a new value): clicking it unselects it.
        toggle_selected(&mut selected, &result("E1", "", ""));
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].torrent.info_hash, "e2");
    }

    #[test]
    fn only_episode_searches_send_an_episode() {
        assert_eq!(search_episode(false, false, " 7 "), 7);
        assert_eq!(search_episode(false, false, "x"), 0);
        assert_eq!(search_episode(true, false, "7"), 0);
        // A watched movie's hidden field says 2; the query must not carry it.
        assert_eq!(search_episode(false, true, "2"), 0);
    }

    #[test]
    fn builtin_sources_are_searchable() {
        let ids = searchable_ids(&seiton_torrent::feed::builtin_sources());
        assert!(ids.contains(&"nyaa".to_string()));
        assert!(ids.contains(&"animetosho".to_string()));
    }

    #[test]
    fn subtitle_date_omits_leading_dot_without_group_or_quality() {
        assert_eq!(subtitle_date(false, ""), None);
        assert_eq!(subtitle_date(true, ""), None);
        assert_eq!(
            subtitle_date(false, "2026-12-20").as_deref(),
            Some("2026-12-20")
        );
        assert_eq!(
            subtitle_date(true, "2026-12-20").as_deref(),
            Some("\u{b7} 2026-12-20")
        );
    }
}
