//! Now Playing page (NAV-12): the anime that is playing (poster, episode, playback progress
//! and the list update), candidates when it was not recognized, and a collapsed Details
//! section with the file, parse and match (#28). The bar under the content stays the compact
//! view.

use gpui::{
    Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use seiton_player::{ConfirmReason, DenyReason, Phase};
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use super::empty_state;
use super::settings::{setting_row, settings_card};
use crate::shell::Shell;

/// How many matcher candidates the page lists (NP-12).
const CANDIDATES: usize = 10;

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

fn value(theme: &Theme, text: impl Into<SharedString>) -> gpui::AnyElement {
    div()
        .max_w(px(360.0))
        .truncate()
        .text_size(ui_size(layout::TEXT_BODY))
        .text_color(theme.text_muted)
        .child(text.into())
        .into_any_element()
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

/// Poster width of the hero area.
const POSTER_W: f32 = 120.0;

impl Shell {
    pub(crate) fn now_playing_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let state = self.state.read(cx);
        let now = &state.now;
        let connected = now.connected;
        let phase = now.phase();
        let recognized = now.recognized.clone();
        let unrecognized = now.unrecognized.clone();
        let position = now.position;
        let (path, media_title) = now.media.clone().unwrap_or((None, None));
        let detection = state.settings.recognition.detection_enabled;
        let anime = recognized.as_ref().and_then(|r| {
            state
                .row(r.anime_id)
                .map(|row| row.anime.clone())
                .or_else(|| state.services.store.get_anime(r.anime_id).ok().flatten())
        });
        let details_open = self.pages.play.details_open;

        let mut body = div().flex().flex_col().gap(px(12.0));

        if recognized.is_none() && unrecognized.is_none() {
            // Only say something when the user can act on it.
            let hint = if !detection {
                "Detection is turned off in Settings > Recognition."
            } else if connected {
                "mpv is open. Play an episode and it shows up here."
            } else {
                "Play an episode in mpv (or use Play next on a list entry) and it shows up here."
            };
            return body.child(
                div()
                    .max_w(px(layout::CONTENT_MAX_W))
                    .flex()
                    .child(empty_state(theme, Icon::Play, "Nothing playing", hint)),
            );
        }

        let name = path
            .as_deref()
            .and_then(|p| std::path::Path::new(p).file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .or(media_title.clone())
            .unwrap_or_default();

        // ---- hero: poster, title, episode, progress and the update action ----
        let progress = position.map(|(t, d)| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(super::progress_bar(
                    theme,
                    t.max(0.0) as u32,
                    Some(d.max(0.0) as u32),
                ))
                .child(
                    div()
                        .flex_none()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_muted)
                        .child(format!("{} / {}", clock(t), clock(d))),
                )
        });
        let hero = match &recognized {
            Some(r) => {
                let id = r.anime_id;
                let total = r.total.map_or("?".to_string(), |t| t.to_string());
                let source = anime.as_ref().and_then(|a| self.poster_of(a, cx));
                let problem = matches!(phase, Phase::Confirming(ConfirmReason::SkipsAhead));
                let update_now = matches!(
                    phase,
                    Phase::Countdown { .. }
                        | Phase::Watching { .. }
                        | Phase::WaitingForClose
                        | Phase::Confirming(_)
                );
                let buttons = div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .when(update_now, |el| {
                        el.child(
                            btn_primary(theme, "Update now")
                                .id("np-page-update")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |s, cx| s.accept_update(cx))
                                })),
                        )
                    })
                    // Cancelled from the now bar: still possible to update from here.
                    .when(matches!(phase, Phase::Cancelled), |el| {
                        el.child(
                            btn_ghost(theme, "Update")
                                .id("np-page-update-late")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |s, cx| s.accept_update(cx))
                                })),
                        )
                    });
                div()
                    .flex()
                    .flex_row()
                    .gap(px(20.0))
                    .child(
                        div()
                            .id("np-page-poster")
                            .flex_none()
                            .cursor_pointer()
                            .child(poster(
                                theme,
                                ("np-page-poster-img", id.0 as usize),
                                source,
                                POSTER_W,
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| this.open_details(id, cx))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("np-page-title")
                                    .cursor_pointer()
                                    .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(r.title.clone())
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.open_details(id, cx)
                                        }),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(ui_size(layout::TEXT_TITLE))
                                    .text_color(theme.text_muted)
                                    .child(format!("Episode {} / {total}", r.number)),
                            )
                            .children(progress)
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(12.0))
                                    .child(buttons)
                                    .child(
                                        div()
                                            .text_size(ui_size(layout::TEXT_SMALL))
                                            .text_color(if problem {
                                                theme.warning
                                            } else {
                                                theme.text_muted
                                            })
                                            .child(phase_text(phase)),
                                    ),
                            ),
                    )
            }
            None => div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child("Not recognized"),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(ui_size(layout::TEXT_BODY))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(name.clone())),
                )
                .children(progress)
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_muted)
                        .child(
                            "Pick it below, or right-click it in your list and choose \
                             \"This is what's playing\".",
                        ),
                ),
        };
        body = body.child(
            settings_card(theme)
                .max_w(px(layout::CONTENT_MAX_W))
                .child(div().p(px(16.0)).child(hero)),
        );

        // ---- NP-12: candidates for unrecognized media ----
        if unrecognized.is_some() {
            let candidates = self
                .state
                .update(cx, |s, _| s.unrecognized_candidates(CANDIDATES));
            let rows = self.candidate_rows(theme, "np-page-cand", candidates, cx);
            body = body
                .child(
                    div()
                        .max_w(px(layout::CONTENT_MAX_W))
                        .flex()
                        .flex_row()
                        .items_end()
                        .justify_between()
                        .child(super::section_title(theme, "Is it one of these?"))
                        .child(
                            btn_ghost(theme, "Search for more")
                                .id("np-page-search-more")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if let Some(q) = this.state.read(cx).unrecognized_query() {
                                        this.search.update(cx, |i, cx| i.set_value(q, window, cx));
                                        this.on_search_enter(false, cx);
                                    }
                                })),
                        ),
                )
                .child(settings_card(theme).child(rows));
        }

        // ---- details: file, parse and match, collapsed by default ----
        body = body.child(
            div()
                .id("np-page-details-toggle")
                .max_w(px(layout::CONTENT_MAX_W))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .cursor_pointer()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .hover(|s| s.text_color(theme.text))
                .child(
                    icon(if details_open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    })
                    .size(px(12.0)),
                )
                .child("Details")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.pages.play.details_open = !this.pages.play.details_open;
                    cx.notify();
                })),
        );
        if !details_open {
            return body;
        }
        let parsed = seiton_matching::ParsedData::parse(&name);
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
        let matched = match &recognized {
            Some(r) => format!("{} (AniList #{})", r.title, r.anime_id.0),
            None => "Not recognized".into(),
        };
        let details = settings_card(theme)
            .child(setting_row(
                theme,
                "mpv",
                "",
                value(
                    theme,
                    if connected {
                        "Connected"
                    } else {
                        "Not running"
                    },
                ),
            ))
            .when_some(path, |el, p| {
                el.child(setting_row(theme, "File", "", value(theme, p)))
            })
            .when_some(media_title, |el, t| {
                el.child(setting_row(theme, "Media title", "", value(theme, t)))
            })
            .child(setting_row(
                theme,
                "Parsed title",
                "",
                value(theme, or_dash(&parsed.title)),
            ))
            .child(setting_row(theme, "Episode", "", value(theme, episode)))
            .child(setting_row(
                theme,
                "Season",
                "",
                value(theme, or_dash(&parsed.season)),
            ))
            .child(setting_row(
                theme,
                "Release group",
                "",
                value(theme, or_dash(&parsed.release_group)),
            ))
            .child(setting_row(
                theme,
                "Matched anime",
                "",
                value(theme, matched),
            ));
        body.child(details)
    }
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
}
