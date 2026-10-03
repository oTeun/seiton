//! Anime details windows (MEDIA-09/10/11/12): metadata, list editing, recognition settings.
//! Each anime opens in its own modeless window (several can be open); window size and
//! position are remembered. Opening refreshes the anime from AniList when online and F5
//! refreshes again; offline the cached data is shown.

use std::collections::HashMap;

use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Div, ElementId, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, TitlebarOptions, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, div, point,
    prelude::FluentBuilder as _, px, size,
};
use gpui_base::input::InputState;
use seiton_core::format::{
    airing_status_name, format_duration_minutes, format_name, format_season,
};
use seiton_core::{Anime, AnimeId, AnimeUserSettings, ListGroup};
use seiton_ui::button::{btn_danger, btn_ghost, btn_primary, icon_button};
use seiton_ui::icons::Icon;
use seiton_ui::input::text_input;
use seiton_ui::menu::{float, popover_card, select_row, select_trigger};
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, hairline, layout};
use seiton_ui::typography::ui_size;

use super::section_title;
use crate::date_picker::{DatePickers, date_field};
use crate::state::AppState;

/// Open details windows by anime, so a second open focuses the existing one.
#[derive(Default)]
pub struct DetailsWindows(HashMap<AnimeId, AnyWindowHandle>);

const DEFAULT_SIZE: (f32, f32) = (760.0, 680.0);
const MIN_SIZE: (f32, f32) = (520.0, 420.0);
/// Each further window opens this much down and right of the remembered position.
const CASCADE: f32 = 28.0;

/// Open (or focus) the details window for `id`. `hint` is used when the anime is neither on
/// the list nor cached yet (a fresh search result).
pub fn open(state: &Entity<AppState>, id: AnimeId, hint: Option<Anime>, cx: &mut App) {
    if let Some(handle) = state.read(cx).details_windows.0.get(&id).copied() {
        if handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
        {
            return;
        }
        state.update(cx, |s, _| {
            s.details_windows.0.remove(&id);
        });
    }
    let (saved, open_count, title) = {
        let s = state.read(cx);
        let anime = lookup(s, id).or(hint.clone());
        let title = anime
            .as_ref()
            .map_or_else(|| SharedString::from("Anime details"), |a| s.title_of(a));
        (
            s.session.details_window.clone(),
            s.details_windows.0.len(),
            title,
        )
    };
    let (w, h) = if saved.width > 0 && saved.height > 0 {
        (
            (saved.width as f32).max(MIN_SIZE.0),
            (saved.height as f32).max(MIN_SIZE.1),
        )
    } else {
        DEFAULT_SIZE
    };
    let offset = CASCADE * (open_count % 8) as f32;
    let bounds = match (saved.x, saved.y) {
        (Some(x), Some(y)) if saved.width > 0 => Bounds::new(
            point(px(x as f32 + offset), px(y as f32 + offset)),
            size(px(w), px(h)),
        ),
        _ => {
            let mut b = Bounds::centered(None, size(px(w), px(h)), cx);
            b.origin.x += px(offset);
            b.origin.y += px(offset);
            b
        }
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(MIN_SIZE.0), px(MIN_SIZE.1))),
        titlebar: Some(TitlebarOptions {
            title: Some(title),
            appears_transparent: false,
            traffic_light_position: None,
        }),
        window_background: WindowBackgroundAppearance::Opaque,
        app_id: Some("seiton".into()),
        ..Default::default()
    };
    let st = state.clone();
    match cx.open_window(options, move |window, cx| {
        cx.new(|cx| DetailsView::new(st, id, hint, window, cx))
    }) {
        Ok(handle) => state.update(cx, |s, _| {
            s.details_windows.0.insert(id, handle.into());
        }),
        Err(e) => tracing::warn!("could not open the details window: {e}"),
    }
}

fn lookup(s: &AppState, id: AnimeId) -> Option<Anime> {
    s.row(id)
        .map(|r| r.anime.clone())
        .or_else(|| s.services.store.get_anime(id).ok().flatten())
}

/// Editable fields of the window (MEDIA-10/11).
pub struct DetailsForm {
    pub display_title: Entity<InputState>,
    pub synonyms: Entity<InputState>,
    pub folder: Entity<InputState>,
    pub notes: Entity<InputState>,
}

pub struct DetailsView {
    state: Entity<AppState>,
    id: AnimeId,
    /// Last known anime, for ones that are neither on the list nor in the cache.
    fallback: Option<Anime>,
    form: DetailsForm,
    select_open: Option<&'static str>,
    dates: DatePickers,
    confirm_remove: bool,
    focus: FocusHandle,
}

impl DetailsView {
    fn new(
        state: Entity<AppState>,
        id: AnimeId,
        hint: Option<Anime>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = |p: &str, window: &mut Window, cx: &mut Context<Self>| {
            let p = p.to_owned();
            cx.new(|cx| InputState::new(window, cx).placeholder(p))
        };
        let form = DetailsForm {
            display_title: field("Use the AniList title", window, cx),
            synonyms: field("Other names, separated by ;", window, cx),
            folder: field("Folder with the episodes", window, cx),
            notes: field("Notes", window, cx),
        };
        // Follow list edits and sync made anywhere in the app.
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        // MEDIA-12: remember the size and position for the next window.
        cx.observe_window_bounds(window, |this, window, cx| {
            if let Some(g) = crate::geometry::capture(window) {
                this.state.update(cx, |s, _| s.session.details_window = g);
            }
        })
        .detach();
        cx.on_release(move |this, cx| {
            let id = this.id;
            this.state.update(cx, |s, _| {
                s.details_windows.0.remove(&id);
                s.save_session();
            });
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut view = Self {
            state,
            id,
            fallback: hint,
            form,
            select_open: None,
            dates: DatePickers::default(),
            confirm_remove: false,
            focus,
        };
        view.fill_form(window, cx);
        view.refresh(cx);
        view
    }

    fn anime(&self, cx: &App) -> Option<Anime> {
        lookup(self.state.read(cx), self.id).or_else(|| self.fallback.clone())
    }

    fn fill_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (user, notes): (AnimeUserSettings, String) = {
            let s = self.state.read(cx);
            (
                s.user.get(&self.id).cloned().unwrap_or_default(),
                s.row(self.id)
                    .map(|r| r.entry.notes.clone())
                    .unwrap_or_default(),
            )
        };
        let f = &self.form;
        let set =
            |e: &Entity<InputState>, v: String, window: &mut Window, cx: &mut Context<Self>| {
                e.update(cx, |i, cx| i.set_value(v, window, cx))
            };
        set(&f.display_title, user.display_title, window, cx);
        set(&f.synonyms, user.synonyms.join("; "), window, cx);
        set(&f.folder, user.folder, window, cx);
        set(&f.notes, notes, window, cx);
    }

    /// Refresh the anime from AniList (on open and F5); offline the cache stays.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let id = self.id;
        let sync = self.state.read(cx).services.sync.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move { sync.refresh_anime(id).await });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(d)) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.fallback = Some(d.anime.clone());
                    this.state.update(cx, |s, cx| {
                        s.request_posters(std::iter::once(&d.anime), cx);
                        cx.notify();
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// MEDIA-11: display title, recognition synonyms, folder; plus the entry notes.
    fn save_personal(&mut self, id: AnimeId, cx: &mut Context<Self>) {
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

    fn remove_confirmed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.state.update(cx, |s, cx| s.remove(id, cx));
        window.remove_window();
    }
}

impl Render for DetailsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        // Its own window: follow the user's font and base size like the main window (UI-18).
        let typography = seiton_ui::typography::Typography::of(cx);
        window.set_rem_size(px(typography.base_size));
        let id = self.id;
        let Some(anime) = self.anime(cx) else {
            return div()
                .size_full()
                .bg(theme.surface_dialog)
                .flex()
                .items_center()
                .justify_center()
                .font_family(typography.family.clone())
                .child(super::loading_row(&theme, "details-loading", "Loading..."))
                .into_any_element();
        };
        let source = crate::posters::poster_for(&self.state, &anime, cx);
        let state = self.state.read(cx);
        let title = state.title_of(&anime);
        let row = state.row(id).cloned();
        let fmt = state.score_format();
        window.set_window_title(&title);

        let t = &anime.titles;
        let mut alt: Vec<String> = [&t.romaji, &t.english, &t.native]
            .into_iter()
            .filter(|s| !s.is_empty() && s.as_str() != title.as_ref())
            .cloned()
            .collect();
        alt.dedup();
        let episodes = anime
            .total_episodes()
            .map_or("?".to_string(), |n| n.to_string());
        let mut info = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(info_line(
                &theme,
                "Type",
                format_name(anime.format).to_string(),
            ))
            .child(info_line(&theme, "Episodes", episodes))
            .child(info_line(
                &theme,
                "Status",
                airing_status_name(anime.status).to_string(),
            ))
            .child(info_line(
                &theme,
                "Season",
                format_season(&anime.season_info(), "Unknown"),
            ));
        if anime.format.is_some_and(|f| !f.is_tv()) || anime.duration.is_some() {
            info = info.child(info_line(
                &theme,
                "Duration",
                format_duration_minutes(anime.duration.unwrap_or(0), "Unknown"),
            ));
        }
        info = info.child(info_line(
            &theme,
            "Score",
            seiton_core::score::format_average(anime.average_score, "-"),
        ));
        if !anime.genres.is_empty() {
            info = info.child(info_line(&theme, "Genres", anime.genres.join(", ")));
        }
        if !anime.studios.is_empty() {
            info = info.child(info_line(&theme, "Studios", anime.studios.join(", ")));
        }
        if !anime.synonyms.is_empty() {
            info = info.child(info_line(&theme, "Synonyms", anime.synonyms.join("; ")));
        }
        let synopsis = seiton_core::html::strip_html(&anime.description);

        let header = div()
            .flex()
            .flex_row()
            .gap(px(20.0))
            .child(
                div()
                    .id("details-poster")
                    .cursor_pointer()
                    .child(poster(
                        &theme,
                        ("details-poster-img", id.0 as usize),
                        source,
                        150.0,
                    ))
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&id.anilist_url()))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(title.clone()),
                    )
                    .children(alt.into_iter().map(|a| {
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_muted)
                            .child(a)
                    }))
                    .child(info),
            );

        // ---- list editing (MEDIA-10) ----
        let list: Div = match row {
            Some(row) => {
                let group = row.entry.status.group();
                let status_open = self.select_open == Some("details-status");
                let score_open = self.select_open == Some("details-score");
                let status_select = div()
                    .relative()
                    .w(px(150.0))
                    .child(
                        select_trigger(&theme, group.name(), status_open)
                            .id("details-status")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.select_open = if this.select_open == Some("details-status") {
                                    None
                                } else {
                                    Some("details-status")
                                };
                                cx.notify();
                            })),
                    )
                    .when(status_open, |el| {
                        let card = popover_card(&theme)
                            .w(px(150.0))
                            .children(ListGroup::ALL.map(|g| {
                                select_row(&theme, g.name(), g == group)
                                    .id(ElementId::from(SharedString::from(format!(
                                        "details-status-{}",
                                        g.name()
                                    ))))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_open = None;
                                        this.state
                                            .update(cx, |s, cx| s.set_status(id, g.status(), cx));
                                    }))
                            }));
                        el.child(float("details-status-menu", card, 34.0))
                    });
                let current_score = row.entry.score;
                let score_select = div()
                    .relative()
                    .w(px(96.0))
                    .child(
                        select_trigger(&theme, fmt.format_or(current_score, "-"), score_open)
                            .id("details-score")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.select_open = if this.select_open == Some("details-score") {
                                    None
                                } else {
                                    Some("details-score")
                                };
                                cx.notify();
                            })),
                    )
                    .when(score_open, |el| {
                        let card = popover_card(&theme).w(px(96.0)).max_h(px(300.0)).children(
                            fmt.steps().into_iter().map(|(v, l)| {
                                select_row(
                                    &theme,
                                    if v == 0 { "-".to_string() } else { l },
                                    v == current_score,
                                )
                                .id(ElementId::from(SharedString::from(format!(
                                    "details-score-{v}"
                                ))))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.select_open = None;
                                        this.state.update(cx, |s, cx| s.set_score(id, v, cx));
                                    },
                                ))
                            }),
                        );
                        el.child(float("details-score-menu", card, 34.0))
                    });
                let total = anime.total_episodes();
                let progress = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        icon_button(&theme, Icon::Minus, row.entry.progress > 0)
                            .id("details-dec")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.increment(id, -1, cx))
                            })),
                    )
                    .child(
                        div()
                            .min_w(px(64.0))
                            .text_size(ui_size(layout::TEXT_BODY))
                            .child(format!(
                                "{} / {}",
                                row.entry.progress,
                                total.map_or("?".to_string(), |t| t.to_string())
                            )),
                    )
                    .child(
                        icon_button(
                            &theme,
                            Icon::Plus,
                            total.is_none_or(|t| row.entry.progress < t),
                        )
                        .id("details-inc")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.update(cx, |s, cx| s.increment(id, 1, cx))
                        })),
                    );
                let rewatching = row.entry.status.is_rewatching();
                // MEDIA-10: started/completed dates, picked from a calendar.
                let date_cell = |key: &'static str,
                                 label: &'static str,
                                 value: seiton_core::FuzzyDate,
                                 start: bool,
                                 cx: &mut Context<Self>| {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_color(theme.text_muted)
                                .text_size(ui_size(layout::TEXT_SMALL))
                                .child(label),
                        )
                        .child(date_field(
                            &theme,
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
                        ))
                };
                let date_row = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(16.0))
                    .child(date_cell(
                        "details-started",
                        "Started",
                        row.entry.started_at,
                        true,
                        cx,
                    ))
                    .child(date_cell(
                        "details-completed",
                        "Completed",
                        row.entry.completed_at,
                        false,
                        cx,
                    ))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_muted)
                            .child(format!("Rewatched {}x", row.entry.repeat)),
                    );
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .pt(px(12.0))
                    .border_t_1()
                    .border_color(hairline(0.08))
                    .child(section_title(&theme, "My list"))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap(px(16.0))
                            .child(status_select)
                            .child(progress)
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_color(theme.text_muted)
                                            .text_size(ui_size(layout::TEXT_SMALL))
                                            .child("Score"),
                                    )
                                    .child(score_select),
                            )
                            .child(
                                btn_ghost(
                                    &theme,
                                    if rewatching {
                                        "Stop rewatching"
                                    } else {
                                        "Rewatch"
                                    },
                                )
                                .id("details-rewatch")
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.state.update(cx, |s, cx| {
                                            s.edit_entry(
                                                id,
                                                |e| {
                                                    if rewatching {
                                                        e.status =
                                                            seiton_core::ListStatus::Completed;
                                                    } else {
                                                        // Rewatch resets progress (MEDIA-10).
                                                        e.status =
                                                            seiton_core::ListStatus::Repeating;
                                                        e.progress = 0;
                                                    }
                                                },
                                                cx,
                                            )
                                        })
                                    },
                                )),
                            ),
                    )
                    .child(date_row)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap(px(8.0))
                            // TOR 9.7 / MEDIA-13: the "Find torrents" drawer in the main window.
                            .child(
                                btn_ghost(&theme, "Find torrents...")
                                    .id("details-torrents")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        crate::desktop::show_main_window(cx);
                                        this.state.update(cx, |s, cx| s.find_torrents(id, cx));
                                    })),
                            )
                            .child(
                                btn_danger(&theme, "Remove from list...")
                                    .id("details-remove")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_remove = true;
                                        cx.notify();
                                    })),
                            ),
                    )
            }
            None => {
                let add = |label: &'static str, group: ListGroup, cx: &mut Context<Self>| {
                    let anime = anime.clone();
                    btn_ghost(&theme, label)
                        .id(ElementId::from(SharedString::from(format!(
                            "details-add-{}",
                            group.name()
                        ))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state
                                .update(cx, |s, cx| s.add_to_list(&anime, group.status(), cx))
                        }))
                };
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .pt(px(12.0))
                    .border_t_1()
                    .border_color(hairline(0.08))
                    .child(
                        btn_primary(&theme, "Add to Planning")
                            .id("details-add-planning")
                            .on_click({
                                let anime = anime.clone();
                                cx.listener(move |this, _, _, cx| {
                                    this.state.update(cx, |s, cx| {
                                        s.add_to_list(&anime, seiton_core::ListStatus::Planning, cx)
                                    })
                                })
                            }),
                    )
                    .child(add("Watching", ListGroup::Watching, cx))
                    .child(add("Completed", ListGroup::Completed, cx))
            }
        };

        let form = &self.form;
        let field = |label: &str, input: &Entity<InputState>| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .w(px(110.0))
                        .flex_none()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(label.to_string())),
                )
                .child(div().flex_1().child(text_input(&theme, input)))
        };
        let in_list = self.state.read(cx).row(id).is_some();
        let personal = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .pt(px(12.0))
            .border_t_1()
            .border_color(hairline(0.08))
            .child(section_title(&theme, "Recognition and notes"))
            .child(field("Display title", &form.display_title))
            .child(field("Synonyms", &form.synonyms))
            .child(field("Folder", &form.folder))
            .when(in_list, |el| el.child(field("Notes", &form.notes)))
            .child(
                div().flex().flex_row().justify_end().child(
                    btn_ghost(&theme, "Save")
                        .id("details-save-personal")
                        .on_click(cx.listener(move |this, _, _, cx| this.save_personal(id, cx))),
                ),
            );

        let confirm = self.confirm_remove.then(|| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .p(px(12.0))
                .rounded(px(layout::PANEL_RADIUS))
                .border_1()
                .border_color(theme.danger.opacity(0.3))
                .bg(theme.danger.opacity(0.05))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(format!("Remove {title} from your AniList list?")),
                )
                .child(
                    btn_ghost(&theme, "Cancel")
                        .id("details-remove-cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_remove = false;
                            cx.notify();
                        })),
                )
                .child(
                    btn_danger(&theme, "Remove")
                        .id("details-remove-confirm")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.remove_confirmed(window, cx)),
                        ),
                )
        });

        div()
            .id("details-root")
            .track_focus(&self.focus)
            .size_full()
            .bg(theme.surface_dialog)
            .text_color(theme.text)
            .font_family(typography.family.clone())
            .text_size(ui_size(layout::TEXT_BODY))
            .overflow_y_scroll()
            .p(px(20.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        let picker = this.dates.close();
                        if this.select_open.take().is_some() || picker || this.confirm_remove {
                            this.confirm_remove = false;
                            cx.notify();
                        } else {
                            window.remove_window();
                        }
                    }
                    "f5" => this.refresh(cx),
                    _ => {}
                }
            }))
            .child(header)
            .children(confirm)
            .child(list)
            .child(personal)
            .when(!synopsis.is_empty(), |el| {
                el.child(
                    div()
                        .pt(px(4.0))
                        .text_size(ui_size(layout::TEXT_BODY))
                        .line_height(ui_size(20.0))
                        .text_color(theme.text_muted)
                        .child(synopsis),
                )
            })
            .into_any_element()
    }
}

fn info_line(theme: &Theme, label: &str, value: String) -> Div {
    div()
        .flex()
        .flex_row()
        .gap(px(8.0))
        .text_size(ui_size(layout::TEXT_SMALL))
        .child(
            div()
                .w(px(84.0))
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
