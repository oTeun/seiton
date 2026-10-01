//! Home dashboard (NAV-10, NP-11): continue watching, upcoming episodes from the cached
//! schedule, recently completed. Renders offline from the store.

use seiton_ui::typography::ui_size;
use std::sync::Arc;

use gpui::{
    ClickEvent, Context, Div, ElementId, InteractiveElement as _, IntoElement as _, MouseButton,
    MouseDownEvent, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    div, prelude::FluentBuilder as _, px,
};
use seiton_core::{AnimeId, ListGroup, ListStatus};
use seiton_ui::icons::Icon;
use seiton_ui::theme::{Theme, layout};

use super::{card, empty_state, section_title};
use crate::shell::{ContextMenu, Shell};
use crate::state::Row;

const CARD_W: f32 = 132.0;

impl Shell {
    pub(crate) fn load_home(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, _| s.posters.forget_missing());
        self.refresh_schedule(false, cx);
    }

    pub(crate) fn anime_card(
        &mut self,
        theme: &Theme,
        key: &str,
        id: AnimeId,
        title: SharedString,
        caption: SharedString,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let anime = self
            .state
            .read(cx)
            .row(id)
            .map(|r| r.anime.clone())
            .or_else(|| self.pages.search.anime(id));
        let source = anime.and_then(|a| self.poster_of(&a, cx));
        let playing = super::list_library::is_playing(self.state.read(cx), id);
        div()
            .id(ElementId::from(SharedString::from(format!(
                "{key}-{}",
                id.0
            ))))
            .cursor_pointer()
            .rounded(px(8.0))
            .child(card(
                theme,
                ElementId::from(SharedString::from(format!("{key}-poster-{}", id.0))),
                source,
                CARD_W,
                title,
                caption,
            ))
            .when(playing, |el| {
                el.relative()
                    .child(super::list_library::playing_badge(theme))
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                this.select(id, cx);
                if ev.click_count() >= 1 {
                    this.open_details(id, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.open_menu(
                        ContextMenu {
                            anime: id,
                            position: ev.position,
                        },
                        cx,
                    )
                }),
            )
            .into_any_element()
    }

    fn card_strip(
        &mut self,
        theme: &Theme,
        key: &str,
        items: Vec<(AnimeId, SharedString, SharedString)>,
        cx: &mut Context<Self>,
    ) -> Div {
        div().flex().flex_row().flex_wrap().gap(px(16.0)).children(
            items
                .into_iter()
                .map(|(id, t, c)| self.anime_card(theme, key, id, t, c, cx)),
        )
    }

    pub(crate) fn home_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let state = self.state.read(cx);
        if state.rows.is_empty() {
            // SHELL-03: first run offers the account setup.
            let no_account = state.viewer.is_none() && state.settings.account.username.is_empty();
            let mut el = div().flex().flex_col().items_center().child(empty_state(
                theme,
                Icon::Home,
                if no_account { "Welcome to Seiton" } else { "Your list is empty" },
                if no_account {
                    "Set up your AniList account now? You can also add anime from Search and sync later."
                } else {
                    "Add anime from Search; they are saved locally and synced to AniList."
                },
            ));
            if no_account {
                el = el.child(
                    seiton_ui::button::btn_primary(theme, "Set up account")
                        .id("first-run-setup")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state
                                .update(cx, |s, cx| s.navigate(crate::nav::Page::Settings, cx))
                        })),
                );
            }
            return el;
        }
        let mut watching: Vec<Arc<Row>> = state.rows_in(ListGroup::Watching).cloned().collect();
        watching.sort_by_key(|r| std::cmp::Reverse(r.entry.updated_at));
        let watching: Vec<_> = watching
            .iter()
            .take(20)
            .map(|r| {
                let next = r.entry.progress + 1;
                let total = r.anime.total_episodes();
                let caption = match total {
                    Some(t) if r.entry.progress >= t => "Finished".to_string(),
                    Some(t) => format!("Next: episode {next} of {t}"),
                    None => format!("Next: episode {next}"),
                };
                (r.anime.id, r.title.clone(), caption.into())
            })
            .collect();

        let now = crate::state::AppState::now();
        let upcoming: Vec<_> = state
            .services
            .store
            .airing_between(now, now + 7 * 86_400)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|a| {
                let r = state.row(a.anime_id)?;
                let when = super::schedule::relative_airing(a.airing_at, now);
                Some((
                    a.anime_id,
                    r.title.clone(),
                    SharedString::from(format!("Ep {} {when}", a.episode)),
                ))
            })
            .take(12)
            .collect();

        let week_ago = now - 7 * 86_400;
        let mut finished: Vec<Arc<Row>> = state
            .rows_in(ListGroup::Completed)
            .filter(|r| r.entry.updated_at >= week_ago || r.entry.status == ListStatus::Completed)
            .cloned()
            .collect();
        finished.sort_by_key(|r| std::cmp::Reverse(r.entry.updated_at));
        let finished: Vec<_> = finished
            .iter()
            .take(8)
            .map(|r| {
                let caption = state.score_format().format_or(r.entry.score, "Unscored");
                (r.anime.id, r.title.clone(), caption.into())
            })
            .collect();

        let watched_week = state
            .services
            .store
            .history_list(500)
            .unwrap_or_default()
            .iter()
            .filter(|h| h.time >= week_ago && h.episode.is_some())
            .count();

        let summary = div()
            .text_size(ui_size(layout::TEXT_BODY))
            .text_color(theme.text_muted)
            .child(format!(
                "{} watching · {} episode updates in the last 7 days",
                state.list_counts[0], watched_week
            ));

        let mut body = div().flex().flex_col().gap(px(14.0)).child(summary);
        body = body.child(section_title(theme, "Continue watching"));
        body = if watching.is_empty() {
            body.child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child("Nothing in Watching. Start something from Planning or Search."),
            )
        } else {
            body.child(self.card_strip(theme, "cw", watching, cx))
        };
        if !upcoming.is_empty() {
            body = body
                .child(section_title(theme, "Airing this week"))
                .child(self.card_strip(theme, "up", upcoming, cx));
        }
        body.when(!finished.is_empty(), |b| {
            b.child(section_title(theme, "Recently completed"))
                .child(self.card_strip(theme, "done", finished, cx))
        })
    }
}
