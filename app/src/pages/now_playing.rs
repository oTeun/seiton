//! Now Playing page (NAV-12): what mpv plays, how the file name was parsed and matched, and
//! the update session (phase and its buttons). The bar under the content stays the compact
//! view; this page shows the details.

use gpui::{
    Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use seiton_player::{ConfirmReason, DenyReason, Phase};
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::icons::Icon;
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

impl Shell {
    pub(crate) fn now_playing_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let state = self.state.read(cx);
        let now = &state.now;
        let connected = now.connected;
        let phase = now.phase();
        let recognized = now.recognized.clone();
        let unrecognized = now.unrecognized.clone();
        let (path, media_title) = now.media.clone().unwrap_or((None, None));
        let detection = state.settings.recognition.detection_enabled;

        let mut body = div().flex().flex_col().gap(px(12.0));
        let player = settings_card(theme)
            .child(setting_row(
                theme,
                "mpv",
                if detection {
                    "Seiton listens to mpv's IPC pipe for what is playing."
                } else {
                    "Detection is turned off in Settings > Recognition."
                },
                value(
                    theme,
                    if connected {
                        "Connected"
                    } else {
                        "Not running"
                    },
                ),
            ))
            .when_some(path.clone(), |el, p| {
                el.child(setting_row(theme, "File", "", value(theme, p)))
            })
            .when_some(media_title.clone(), |el, t| {
                el.child(setting_row(theme, "Media title", "", value(theme, t)))
            });
        body = body
            .child(super::section_title(theme, "Player"))
            .child(player);

        if recognized.is_none() && unrecognized.is_none() {
            // Centred under the 720 px cards above, not the whole page.
            return body.child(div().max_w(px(720.0)).flex().child(empty_state(
                theme,
                Icon::Play,
                "Nothing playing",
                "Play an episode in mpv (or use Play next on a list entry) and it shows up here.",
            )));
        }

        // ---- recognition details ----
        let name = path
            .as_deref()
            .and_then(|p| std::path::Path::new(p).file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .or(media_title.clone())
            .unwrap_or_default();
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
        let mut rec = settings_card(theme)
            .child(setting_row(
                theme,
                "Parsed title",
                "From the file name (habari parser).",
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
            ));
        rec = match (&recognized, &unrecognized) {
            (Some(r), _) => {
                let id = r.anime_id;
                rec.child(setting_row(
                    theme,
                    "Matched anime",
                    &format!("AniList #{}", id.0),
                    btn_ghost(theme, r.title.clone())
                        .id("np-page-details")
                        .on_click(cx.listener(move |this, _, _, cx| this.open_details(id, cx)))
                        .into_any_element(),
                ))
            }
            (None, Some(_)) => rec.child(setting_row(
                theme,
                "Matched anime",
                "Pick it below, or right-click it in your list and choose \"This is what's                  playing\".",
                value(theme, "Not recognized"),
            )),
            _ => rec,
        };
        body = body
            .child(super::section_title(theme, "Recognition"))
            .child(rec);

        // ---- NP-12: candidates for unrecognized media ----
        if unrecognized.is_some() {
            let candidates = self
                .state
                .update(cx, |s, _| s.unrecognized_candidates(CANDIDATES));
            let rows = self.candidate_rows(theme, "np-page-cand", candidates, cx);
            body = body
                .child(
                    div()
                        .max_w(px(720.0))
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
                .child(settings_card(theme).overflow_hidden().child(rows));
        }

        // ---- update session ----
        if let Some(r) = recognized {
            let total = r.total.map_or("?".to_string(), |t| t.to_string());
            let buttons = div()
                .flex()
                .flex_row()
                .gap(px(6.0))
                .when(
                    matches!(
                        phase,
                        Phase::Countdown { .. } | Phase::WaitingForClose | Phase::Confirming(_)
                    ),
                    |el| {
                        el.child(
                            btn_primary(theme, "Update now")
                                .id("np-page-update")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |s, cx| s.accept_update(cx))
                                })),
                        )
                        .child(
                            btn_ghost(theme, "Cancel")
                                .id("np-page-cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |s, cx| s.cancel_update(cx))
                                })),
                        )
                    },
                )
                .when(matches!(phase, Phase::Cancelled), |el| {
                    el.child(
                        btn_ghost(theme, "Update")
                            .id("np-page-update-late")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.accept_update(cx))
                            })),
                    )
                })
                .into_any_element();
            body = body
                .child(super::section_title(theme, "List update"))
                .child(
                    settings_card(theme)
                        .child(setting_row(
                            theme,
                            &format!("Episode {}/{}", r.number, total),
                            &phase_text(phase),
                            buttons,
                        ))
                        .child(div().h(px(4.0))),
                );
        }
        body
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
        assert!(phase_text(Phase::Denied(DenyReason::OutsideLibrary)).contains("library"));
    }
}
