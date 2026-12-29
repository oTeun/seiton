//! After the last episode: inline Score & Sequel strip inside `NowPlayingPage` (#417).
//!
//! Shown directly inside the Now Playing column once the final episode ends, using the user's
//! AniList `ScoreFormat` and routing all edits through `AppState` -> `Store::apply_edit` and the
//! sync queue. Skipped automatically when the anime already has a score and has no sequel.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use seiton_core::{Anime, AnimeId, ListStatus, RelationType, ScoreFormat};
use seiton_ui::button::btn_primary;
use seiton_ui::cut_text::cut_text;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::score::score_text;
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::{tabular, ui_size};

use super::{COLUMN_W, NowPlayingPage, Playing, Show};

struct SequelInfo {
    id: AnimeId,
    title: SharedString,
    date: Option<String>,
    on_list: bool,
    anime: Option<Anime>,
}

impl NowPlayingPage {
    /// Post-finale Score & Sequel panel inside the Now Playing column (#417).
    /// Returns `None` unless the last episode is over and either unscored or has a sequel.
    pub(super) fn np_finale(
        &self,
        theme: &Theme,
        p: &Playing,
        show: &Show,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let at_finale_end = p.standing.over
            || (p.standing.completed && p.standing.phase == seiton_player::Phase::Committed)
            || (p
                .position
                .is_some_and(|(at, of)| of > 1.0 && at >= of - 0.5 && p.paused));
        if !at_finale_end {
            return None;
        }
        let total = p.standing.total?;
        if p.standing.episodes.1 < total {
            return None;
        }
        let s = self.state.read(cx);
        let id = show.id;
        let current_score = s.row(id).map_or(0, |r| r.entry.score);
        let fmt = s.score_format();
        let anime = show.anime.as_ref().or_else(|| s.anime(id))?;
        let sequel = anime
            .relations
            .iter()
            .find(|rel| rel.relation_type == RelationType::Sequel)
            .map(|rel| {
                let seq_anime = s.anime(rel.id).cloned();
                let title: SharedString =
                    seq_anime
                        .as_ref()
                        .map(|a| s.title_of(a))
                        .unwrap_or_else(|| {
                            if rel.title.is_empty() {
                                format!("Anime #{}", rel.id).into()
                            } else {
                                rel.title.clone().into()
                            }
                        });
                let date = seq_anime.as_ref().and_then(sequel_date);
                let on_list = s.row(rel.id).is_some();
                SequelInfo {
                    id: rel.id,
                    title,
                    date,
                    on_list,
                    anime: seq_anime,
                }
            });

        // #417: Skipped when the anime already has a score and there is no sequel.
        if current_score > 0 && sequel.is_none() {
            return None;
        }

        let score_choices = quick_score_choices(fmt);
        let score_block = div()
            .flex()
            .flex_col()
            .gap(px(layout::SPACE_XS_SM))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(if current_score > 0 {
                        format!("Score \u{b7} {}", fmt.format(current_score))
                    } else {
                        "Score".into()
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(layout::SPACE_XS))
                    .children(score_choices.into_iter().map(|(val, label)| {
                        let active = current_score == val;
                        div()
                            .id(("np-finale-score", val as usize))
                            .px(px(layout::SPACE_SM))
                            .py(px(layout::SPACE_XS))
                            .rounded(px(layout::CONTROL_RADIUS))
                            .border_1()
                            .border_color(if active { theme.accent } else { theme.border })
                            .bg(if active {
                                theme.accent.opacity(0.18)
                            } else {
                                theme.surface_raised
                            })
                            .cursor_pointer()
                            .hover(|s| s.border_color(theme.accent))
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .font_features(tabular())
                            .child(score_text(theme, label))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.set_score(id, val, cx));
                                cx.notify();
                            }))
                    })),
            );

        let sequel_block = sequel.map(|seq| {
            let seq_id = seq.id;
            let seq_anime = seq.anime;
            div()
                .pt(px(layout::SPACE_MD))
                .border_t_1()
                .border_color(theme.border)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(layout::SPACE_MD))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(layout::SPACE_2XS))
                        .child(
                            div()
                                .text_size(ui_size(layout::TEXT_SMALL))
                                .text_color(theme.text_muted)
                                .child(match &seq.date {
                                    Some(d) => format!("Sequel \u{b7} {d}"),
                                    None => "Sequel".into(),
                                }),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(ui_size(layout::TEXT_BODY))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text)
                                .child(cut_text(seq.title)),
                        ),
                )
                .child(if seq.on_list {
                    div()
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(layout::SPACE_XS))
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.accent)
                        .child(icon(Icon::Check).size(px(14.0)))
                        .child("On list")
                        .into_any_element()
                } else {
                    btn_primary(theme, "Add to Planning")
                        .id("np-finale-sequel")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let anime = seq_anime.clone();
                            this.state.update(cx, |s, cx| match anime {
                                Some(a) => s.add_to_list(&a, ListStatus::Planning, cx),
                                None => s.set_status(seq_id, ListStatus::Planning, cx),
                            });
                            cx.notify();
                        }))
                        .into_any_element()
                })
        });

        Some(
            div()
                .id("np-finale-panel")
                .w_full()
                .max_w(px(COLUMN_W + 2.0 * layout::SPACE_XL))
                .mx_auto()
                .mt(px(layout::SPACE_LG))
                .px(px(layout::SPACE_XL))
                .child(
                    div()
                        .p(px(layout::SPACE_LG))
                        .rounded(px(layout::PANEL_RADIUS))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.panel())
                        .flex()
                        .flex_col()
                        .gap(px(layout::SPACE_MD))
                        .child(score_block)
                        .children(sequel_block),
                )
                .into_any_element(),
        )
    }
}

fn quick_score_choices(fmt: ScoreFormat) -> Vec<(u8, String)> {
    match fmt {
        ScoreFormat::Point3 | ScoreFormat::Point5 | ScoreFormat::Point10 => fmt
            .choices(None)
            .into_iter()
            .filter(|(v, _, _)| *v > 0)
            .map(|(v, l, _)| (v, l))
            .collect(),
        ScoreFormat::Point10Decimal | ScoreFormat::Point100 => (1..=10)
            .map(|step| {
                let raw = step * 10;
                (raw, fmt.format(raw))
            })
            .collect(),
    }
}

fn sequel_date(a: &Anime) -> Option<String> {
    let d = a.start_date;
    if d.year > 0 && d.month > 0 && d.day > 0 {
        return Some(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day));
    }
    match (a.season, a.season_year) {
        (Some(s), Some(y)) => Some(format!("{s} {y}")),
        (None, Some(y)) => Some(y.to_string()),
        _ => (d.year > 0).then(|| d.year.to_string()),
    }
}
