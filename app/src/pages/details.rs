//! Anime details dialog (MEDIA-09/10/12): metadata on the left and top, list editing below.
//! Opening it refreshes the anime from AniList when online (F5 behaviour); offline it shows
//! the cached data.

use gpui::{
    AnyElement, Context, Div, ElementId, InteractiveElement as _, IntoElement as _, KeyDownEvent,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use seiton_core::format::{
    airing_status_name, format_duration_minutes, format_name, format_season,
};
use seiton_core::{Anime, AnimeId, ListGroup};
use seiton_ui::button::{btn_danger, btn_ghost, btn_primary, icon_button};
use seiton_ui::dialog::modal;
use seiton_ui::icons::Icon;
use seiton_ui::menu::{float, popover_card, select_row, select_trigger};
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, hairline, layout};
use seiton_ui::typography::ui_size;

use super::{section_title, text_field};
use crate::shell::{Confirm, Shell};
use crate::state::AppState;
use gpui::Entity;
use gpui_base::input::InputState;
use seiton_core::AnimeUserSettings;
use seiton_ui::input::text_input;

/// Editable fields of the dialog (MEDIA-10/11).
pub struct DetailsForm {
    pub display_title: Entity<InputState>,
    pub synonyms: Entity<InputState>,
    pub folder: Entity<InputState>,
    pub notes: Entity<InputState>,
}

impl DetailsForm {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        Self {
            display_title: text_field(window, cx, "Use the AniList title"),
            synonyms: text_field(window, cx, "Other names, separated by ;"),
            folder: text_field(window, cx, "Folder with the episodes"),
            notes: text_field(window, cx, "Notes"),
        }
    }

    fn fill(
        &self,
        user: &AnimeUserSettings,
        notes: String,
        window: &mut Window,
        cx: &mut Context<Shell>,
    ) {
        let set =
            |e: &Entity<InputState>, v: String, window: &mut Window, cx: &mut Context<Shell>| {
                e.update(cx, |i, cx| i.set_value(v, window, cx))
            };
        set(&self.display_title, user.display_title.clone(), window, cx);
        set(&self.synonyms, user.synonyms.join("; "), window, cx);
        set(&self.folder, user.folder.clone(), window, cx);
        set(&self.notes, notes, window, cx);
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

impl Shell {
    /// Anime for the dialog: list row, search result or cache.
    fn details_anime(&self, id: AnimeId, cx: &Context<Self>) -> Option<Anime> {
        let state = self.state.read(cx);
        state
            .row(id)
            .map(|r| r.anime.clone())
            .or_else(|| self.pages.search.anime(id))
            .or_else(|| state.services.store.get_anime(id).ok().flatten())
    }

    /// Refresh the dialog's anime from AniList (MEDIA-12).
    pub(crate) fn refresh_details(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        let sync = self.state.read(cx).services.sync.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move { sync.refresh_anime(id).await });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(d)) = task.await {
                let _ = this.update(cx, |this, cx| {
                    if let Some(a) = this.pages.search.results.iter_mut().find(|a| a.id == id) {
                        *a = d.anime.clone();
                    }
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
        let f = &self.pages.details_form;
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

    fn close_details(&mut self, cx: &mut Context<Self>) {
        self.pages.details = None;
        self.select_open = None;
        cx.notify();
    }

    pub(crate) fn render_details(
        &mut self,
        id: AnimeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let Some(anime) = self.details_anime(id, cx) else {
            self.pages.details = None;
            return div().into_any_element();
        };
        if self.pages.details_loaded != Some(id) {
            self.pages.details_loaded = Some(id);
            let (user, notes) = {
                let s = self.state.read(cx);
                (
                    s.user.get(&id).cloned().unwrap_or_default(),
                    s.row(id).map(|r| r.entry.notes.clone()).unwrap_or_default(),
                )
            };
            self.pages.details_form.fill(&user, notes, window, cx);
            self.refresh_details(id, cx);
            self.state
                .update(cx, |s, cx| s.request_posters(std::iter::once(&anime), cx));
        }
        let source = self.poster_of(&anime, cx);
        let state = self.state.read(cx);
        let title = state.title_of(&anime);
        let row = state.row(id).cloned();
        let fmt = state.score_format();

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
                let dates = format!(
                    "Started {} · Completed {} · Rewatched {}x",
                    row.entry.started_at.display("-"),
                    row.entry.completed_at.display("-"),
                    row.entry.repeat
                );
                let date_button = |key: &'static str,
                                   label: &'static str,
                                   start: bool,
                                   clear: bool,
                                   cx: &mut Context<Self>| {
                    btn_ghost(&theme, label)
                        .id(key)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let today = AppState::today();
                            let v = if clear {
                                seiton_core::FuzzyDate::EMPTY
                            } else {
                                today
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
                        }))
                };
                let date_buttons = div()
                    .flex()
                    .flex_row()
                    .gap(px(4.0))
                    .child(date_button("start-today", "Started today", true, false, cx))
                    .child(date_button("start-clear", "Clear start", true, true, cx))
                    .child(date_button(
                        "finish-today",
                        "Finished today",
                        false,
                        false,
                        cx,
                    ))
                    .child(date_button("finish-clear", "Clear finish", false, true, cx));
                let title_for_remove = row.title.clone();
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
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_muted)
                            .child(dates),
                    )
                    .child(date_buttons)
                    .child(
                        div().flex().flex_row().justify_end().child(
                            btn_danger(&theme, "Remove from list...")
                                .id("details-remove")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.pages.details = None;
                                    this.confirm = Some(Confirm::Remove {
                                        anime: id,
                                        title: title_for_remove.clone(),
                                    });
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

        let form = &self.pages.details_form;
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

        let card = div()
            .id("details-card")
            .w(px(720.0))
            .max_h(window.viewport_size().height * 0.86)
            .rounded(px(layout::DIALOG_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_dialog)
            .overflow_y_scroll()
            .p(px(20.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.select_open.is_none() {
                    this.close_details(cx);
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => this.close_details(cx),
                    "f5" => {
                        if let Some(id) = this.pages.details {
                            this.refresh_details(id, cx);
                        }
                    }
                    _ => {}
                }
            }))
            .child(
                div().flex().flex_row().justify_end().child(
                    icon_button(&theme, Icon::Close, true)
                        .id("details-close")
                        .on_click(cx.listener(|this, _, _, cx| this.close_details(cx))),
                ),
            )
            .child(header)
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
            });
        modal("details", window.viewport_size(), div().child(card))
    }
}
