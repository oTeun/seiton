//! "Find torrents" drawer (spec 9.7, 12, 14.6) and the per-anime torrent search settings
//! (MEDIA-13, 11.7): provider, smart search, episode/resolution/batch/best-release options,
//! results with episode previews and multi-select download.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_core::AnimeId;
use seiton_torrent::AnimeLookup as _;
use seiton_torrent::download::FileSelection;
use seiton_torrent::filter;
use seiton_torrent::repo::AnimePrefs;
use seiton_torrent::search::{
    DownloadInfo, SmartSearchOptions, TorrentPreview, download_info, provider_settings,
    should_look_for_batches,
};
use seiton_torrent::{SearchRequest, SearchResponse};
use seiton_ui::badge::{badge, badge_accent, badge_success, notice_chip};
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::dialog::{dialog_card, dialog_title, modal, text_tooltip};
use seiton_ui::theme::{Theme, hairline, layout, wash};
use seiton_ui::toggle::toggle_switch;
use seiton_ui::typography::ui_size;

use super::torrents::{caption, checkbox, input_field, labeled, read_input, select_box};
use super::torrents_filters::new_input;
use crate::nav::Page;
use crate::shell::Shell;
use crate::state::AppState;

pub struct FindDrawer {
    media_id: AnimeId,
    title: SharedString,
    provider: String,
    smart: bool,
    query: Entity<InputState>,
    episode: Entity<InputState>,
    resolution: String,
    batch: bool,
    best: bool,
    info: DownloadInfo,
    is_movie: bool,
    results: Vec<TorrentPreview>,
    stale: bool,
    selected: Vec<usize>,
    loading: bool,
    error: Option<String>,
    destination: Entity<InputState>,
    smart_select: bool,
    search_title: Entity<InputState>,
    use_first_synonym: bool,
    fansub: String,
    generation: u64,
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
    /// Open the drawer for an anime (details window button, anime context menu).
    pub(crate) fn open_find_torrents(
        &mut self,
        id: AnimeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (view, provider, available) = self.state.update(cx, |s, _| {
            let lookup = s.torrent_lookup();
            (
                lookup.anime(id).cloned(),
                s.torrent.settings.discovery.search_source_id.clone(),
                s.available_episodes(id),
            )
        });
        let Some(view) = view else {
            self.state.update(cx, |s, cx| {
                s.flash(
                    "This anime is not cached yet; open its details first.",
                    true,
                );
                cx.notify();
            });
            return;
        };
        let svc = self.state.read(cx).services.torrents.clone();
        let info = download_info(&view, &available, 0);
        let episode = info
            .episodes_to_download
            .first()
            .copied()
            .unwrap_or(view.last_watched + 1);
        let batch = should_look_for_batches(&info, view.date_end, AppState::today());
        let has_search = self
            .state
            .read(cx)
            .torrent
            .sources
            .iter()
            .find(|s| s.id == provider)
            .is_some_and(|s| s.search_url.is_some());
        let smart = provider_settings(&provider, has_search).can_smart_search;
        let prefs = svc.anime_prefs(id);
        let dest = self.default_destination(id, cx);
        self.pages.torrents.find = Some(FindDrawer {
            media_id: id,
            title: view.preferred_title.clone().into(),
            provider,
            smart,
            query: new_input(window, cx, ""),
            episode: new_input(window, cx, &episode.to_string()),
            resolution: String::new(),
            batch,
            best: false,
            is_movie: view.is_movie_or_single_episode(),
            info,
            results: Vec::new(),
            stale: false,
            selected: Vec::new(),
            loading: false,
            error: None,
            destination: new_input(window, cx, &dest.display().to_string()),
            smart_select: false,
            search_title: new_input(window, cx, &prefs.search_title),
            use_first_synonym: prefs.use_first_synonym,
            fansub: filter::fansub_preference_text(&svc.fansub_groups(id)),
            generation: 0,
        });
        self.run_find(false, cx);
    }

    fn run_find(&mut self, fresh: bool, cx: &mut Context<Self>) {
        let Some(d) = self.pages.torrents.find.as_mut() else {
            return;
        };
        let req = SearchRequest {
            media_id: d.media_id,
            providers: vec![d.provider.clone()],
            smart: d.smart,
            options: SmartSearchOptions {
                query: d.query.read(cx).value().trim().to_string(),
                batch: d.batch,
                episode_number: d.episode.read(cx).value().trim().parse().unwrap_or(0),
                resolution: d.resolution.clone(),
                best_releases: d.best,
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
                        d.results = resp.torrents;
                    }
                    Err(e) => {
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
        let selection = (d.smart_select && torrents.len() == 1 && torrents[0].is_batch)
            .then(|| FileSelection::Episodes(d.info.episodes_to_download.clone()));
        let n = torrents.len();
        let media = d.media_id;
        self.state.update(cx, |s, cx| {
            s.services.torrents.download_results(
                &torrents,
                Some(media),
                (!dest.is_empty()).then(|| PathBuf::from(dest)),
                selection,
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
        let can_smart = sources
            .iter()
            .find(|(id, _, _)| *id == d.provider)
            .is_some_and(|(_, _, s)| *s);
        let provider_sel = select_box(
            &theme,
            open.as_deref(),
            "find-provider",
            180.0,
            &d.provider,
            sources
                .iter()
                .map(|(id, n, _)| (id.clone(), n.clone()))
                .collect(),
            move |this, v, _, cx| {
                let smart = provider_settings(&v, true).can_smart_search;
                if let Some(d) = this.pages.torrents.find.as_mut() {
                    d.provider = v;
                    d.smart = smart;
                }
                this.run_find(false, cx);
            },
            cx,
        );
        let res_sel = select_box(
            &theme,
            open.as_deref(),
            "find-res",
            110.0,
            &d.resolution,
            [
                ("", "Any"),
                ("1080", "1080"),
                ("720", "720"),
                ("540", "540"),
                ("480", "480"),
            ]
            .iter()
            .map(|(v, l)| (v.to_string(), SharedString::from(*l)))
            .collect(),
            |this, v, _, cx| {
                if let Some(d) = this.pages.torrents.find.as_mut() {
                    d.resolution = v;
                }
                this.run_find(false, cx);
            },
            cx,
        );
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
                .gap(px(6.0))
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
                .child(caption(&theme, label.to_string()))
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
        let options = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_end()
            .gap(px(10.0))
            .child(labeled(&theme, "Provider", provider_sel))
            .child(smart_el)
            .when(d.smart, |el| {
                el.child(
                    div()
                        .w(px(80.0))
                        .child(input_field(&theme, "Episode", &d.episode)),
                )
                .child(labeled(&theme, "Resolution", res_sel))
                .child(switch(
                    "find-batch",
                    "Batch",
                    d.batch,
                    true,
                    |d| d.batch = !d.batch,
                    cx,
                ))
                .child(switch(
                    "find-best",
                    "Best releases",
                    d.best,
                    d.provider == "nyaa",
                    |d| d.best = !d.best,
                    cx,
                ))
            });
        let query_row = div()
            .flex()
            .flex_row()
            .items_end()
            .gap(px(8.0))
            .child(div().flex_1().child(input_field(
                &theme,
                if d.smart {
                    "Query (empty = the anime's titles)"
                } else {
                    "Query"
                },
                &d.query,
            )))
            .child(
                btn_primary(&theme, "Search")
                    .id("find-search")
                    .on_click(cx.listener(|this, _, _, cx| this.run_find(false, cx))),
            )
            .child(
                btn_ghost(&theme, "Refresh")
                    .id("find-refresh")
                    .tooltip(text_tooltip("Search again, bypassing the cache"))
                    .on_click(cx.listener(|this, _, _, cx| this.run_find(true, cx))),
            );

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
                badges = badges.child(badge_success(&theme, "Confirmed"));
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
                    .gap(px(8.0))
                    .px(px(6.0))
                    .py(px(5.0))
                    .border_b_1()
                    .border_color(hairline(0.05))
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
            caption(&theme, "No torrents found.").into_any_element()
        } else if d.stale {
            notice_chip(&theme, false, "Offline: cached results.").into_any_element()
        } else {
            caption(&theme, format!("{} torrents", d.results.len())).into_any_element()
        };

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
        let footer = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(input_field(&theme, "Destination", &d.destination))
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
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(
                        btn_ghost(&theme, "Close")
                            .id("find-close")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pages.torrents.find = None;
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        btn_primary(
                            &theme,
                            if n == 1 {
                                "Download 1 torrent".to_string()
                            } else {
                                format!("Download {n} torrents")
                            },
                        )
                        .id("find-download")
                        .when(n == 0, |el| el.opacity(0.4))
                        .on_click(cx.listener(|this, _, _, cx| this.find_download(cx))),
                    ),
            );

        // MEDIA-13: per-anime search title.
        let media = d.media_id;
        let use_first = d.use_first_synonym;
        let search_title = d.search_title.clone();
        let prefs =
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .pt(px(8.0))
                .border_t_1()
                .border_color(hairline(0.08))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_end()
                        .gap(px(8.0))
                        .child(div().flex_1().child(input_field(
                            &theme,
                            "Torrent search title (empty = default)",
                            &search_title,
                        )))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(checkbox(&theme, use_first).id("find-first-syn").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        if let Some(d) = this.pages.torrents.find.as_mut() {
                                            d.use_first_synonym = !d.use_first_synonym;
                                        }
                                        cx.notify();
                                    }),
                                ))
                                .child(caption(&theme, "Use the first alternative title")),
                        )
                        .child(btn_ghost(&theme, "Save").id("find-prefs-save").on_click(
                            cx.listener(move |this, _, _, cx| {
                                let title = read_input(&search_title, cx);
                                let first = this
                                    .pages
                                    .torrents
                                    .find
                                    .as_ref()
                                    .is_some_and(|d| d.use_first_synonym);
                                this.state.update(cx, |s, cx| {
                                    s.services.torrents.set_anime_prefs(
                                        media,
                                        AnimePrefs {
                                            search_title: title,
                                            use_first_synonym: first,
                                        },
                                    );
                                    s.torrent_list_changed();
                                    s.flash("Torrent search title saved.", false);
                                    cx.notify();
                                });
                            }),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(caption(
                            &theme,
                            format!("Fansub group preference: {}", d.fansub),
                        ))
                        .child(div().flex_1())
                        .child(
                            btn_ghost(&theme, "Search the feed for this anime")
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
                        .child(
                            btn_ghost(&theme, "New auto-download rule...")
                                .id("find-rule")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.pages.torrents.find = None;
                                    this.state
                                        .update(cx, |s, cx| s.navigate(Page::Torrents, cx));
                                    this.open_new_rule(Some(media), None, window, cx);
                                })),
                        ),
                );

        let card = dialog_card(&theme)
            .w(px(780.0))
            .id("find-card")
            .child(dialog_title(&theme, format!("Find torrents · {}", d.title)))
            .child(options)
            .child(query_row)
            .child(status)
            .child(
                div()
                    .id("find-results")
                    .max_h(px(320.0))
                    .overflow_y_scroll()
                    .child(results),
            )
            .child(footer)
            .child(prefs);
        Some(modal(
            "find-modal",
            window.viewport_size(),
            div().child(card),
        ))
    }
}
