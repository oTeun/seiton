//! Statistics page (STAT-01..03): list totals, score distribution and local data sizes.
//! List numbers are computed from the in-memory rows on every render (cheap); the image
//! cache is measured on a background thread when the page opens or on F5.

use std::path::Path;

use gpui::{
    Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use seiton_core::ListGroup;
use seiton_core::stats::{
    ListStats, SCORE_BUCKETS, distribution_labels, format_bytes, format_deviation,
    format_long_duration, format_mean_score, format_short_duration,
};
use seiton_store::CacheKind;
use seiton_ui::theme::{Theme, ink, layout};
use seiton_ui::typography::ui_size;

use super::section_title;
use super::settings::{setting_row, settings_card};
use crate::shell::Shell;
use crate::state::OrLog;

const BAR_MAX_H: f32 = 140.0;

/// Measured local data (STAT-03).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalData {
    pub image_files: u64,
    pub image_bytes: u64,
    pub metadata_rows: u64,
    pub metadata_bytes: u64,
}

#[derive(Default)]
pub struct StatsState {
    pub local: Option<LocalData>,
    pub busy: bool,
}

/// Count regular files and their total size directly inside `dir` (recursing into
/// subdirectories). A missing directory counts as empty.
pub fn dir_usage(dir: &Path) -> (u64, u64) {
    let mut files = 0;
    let mut bytes = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
                stack.push(e.path());
            } else if meta.is_file() {
                files += 1;
                bytes += meta.len();
            }
        }
    }
    (files, bytes)
}

fn stat_tile(theme: &Theme, label: &str, value: String, hint: Option<String>) -> Div {
    stat_tile_full(theme, label, value, None, hint)
}

/// [`stat_tile`] whose value is short with the full value in a tooltip (D7).
fn stat_tile_full(
    theme: &Theme,
    label: &str,
    value: String,
    full: Option<String>,
    hint: Option<String>,
) -> Div {
    let mut el = div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .p(px(14.0))
        .rounded(px(layout::PANEL_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_card)
        .child(
            div()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .child(SharedString::from(label.to_string())),
        )
        .child(
            div()
                .id(SharedString::from(format!("stat-{label}")))
                .text_size(ui_size(layout::TEXT_TITLE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(value)
                .when_some(full, |el, full| {
                    el.tooltip(seiton_ui::dialog::text_tooltip(full))
                }),
        );
    if let Some(h) = hint {
        el = el.child(
            div()
                .text_size(ui_size(layout::TEXT_TINY))
                .text_color(theme.text_faint)
                .child(h),
        );
    }
    el
}

impl Shell {
    /// Measure the image cache and metadata off the UI thread.
    pub(crate) fn load_stats(&mut self, cx: &mut Context<Self>) {
        if self.pages.stats.busy {
            return;
        }
        self.pages.stats.busy = true;
        let services = self.state.read(cx).services.clone();
        let task = cx.background_executor().spawn(async move {
            let (image_files, image_bytes) = dir_usage(&services.dirs.images_dir());
            let meta = services
                .store
                .cache_size(CacheKind::Metadata)
                .or_log("the cache size");
            LocalData {
                image_files,
                image_bytes,
                metadata_rows: meta.rows,
                metadata_bytes: meta.bytes,
            }
        });
        cx.spawn(async move |this, cx| {
            let local = task.await;
            let _ = this.update(cx, |this, cx| {
                this.pages.stats.busy = false;
                this.pages.stats.local = Some(local);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn statistics_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let state = self.state.read(cx);
        let format = state.score_format();
        let stats = ListStats::compute(state.rows.iter().map(|r| (&r.entry, &r.anime)));

        // STAT-01: list totals.
        let groups = ListGroup::ALL
            .iter()
            .zip(stats.by_group)
            .filter(|(_, n)| *n > 0)
            .map(|(g, n)| format!("{n} {}", g.name().to_lowercase()))
            .collect::<Vec<_>>()
            .join(" · ");
        // Three columns: six tiles fill two rows with no orphan half row (D7).
        let tiles = div()
            .grid()
            .grid_cols(3)
            .gap(px(12.0))
            .child(stat_tile(
                theme,
                "Anime in list",
                stats.anime_count.to_string(),
                (!groups.is_empty()).then_some(groups),
            ))
            .child(stat_tile(
                theme,
                "Episodes watched",
                stats.episodes_watched.to_string(),
                Some("Rewatches included".into()),
            ))
            .child(stat_tile_full(
                theme,
                "Time spent watching",
                format_short_duration(stats.minutes_watched),
                Some(format_long_duration(stats.minutes_watched)),
                Some("Episodes × episode length".into()),
            ))
            .child(stat_tile_full(
                theme,
                "Time to complete planned",
                format_short_duration(stats.minutes_planned),
                Some(format_long_duration(stats.minutes_planned)),
                Some("Remaining episodes of everything not completed or dropped".into()),
            ))
            .child(stat_tile(
                theme,
                "Mean score",
                format_mean_score(format, &stats, "-"),
                Some(format!("{} scored", stats.scored)),
            ))
            .child(stat_tile(
                theme,
                "Standard deviation",
                format_deviation(format, &stats, "-"),
                None,
            ));

        // STAT-02: score distribution, labels in the user's format.
        let labels = distribution_labels(format);
        let ratios = stats.distribution_ratios();
        let mut bars = div()
            .h(px(BAR_MAX_H + 44.0))
            .flex()
            .flex_row()
            .items_end()
            .gap(px(10.0));
        for i in 0..SCORE_BUCKETS {
            let n = stats.distribution[i];
            let h = if n > 0 {
                (ratios[i] * BAR_MAX_H).max(3.0)
            } else {
                3.0
            };
            bars = bars.child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_TINY))
                            .text_color(theme.text_muted)
                            .child(n.to_string()),
                    )
                    .child(div().w_full().h(px(h)).rounded(px(4.0)).bg(if n > 0 {
                        theme.accent_strong
                    } else {
                        ink(0.06)
                    }))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_muted)
                            .truncate()
                            .child(labels[i].clone()),
                    ),
            );
        }
        let distribution = settings_card(theme)
            .p(px(16.0))
            .child(if stats.scored == 0 {
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child("No scores yet. Scored entries appear here.")
                    .into_any_element()
            } else {
                bars.into_any_element()
            });

        // STAT-03: local database.
        let local = self.pages.stats.local;
        let measuring = || "Measuring...".to_string();
        let meta = local.map_or_else(measuring, |l| {
            format!(
                "{} anime · {}",
                l.metadata_rows,
                format_bytes(l.metadata_bytes)
            )
        });
        let images = local.map_or_else(measuring, |l| {
            format!("{} files · {}", l.image_files, format_bytes(l.image_bytes))
        });
        let value = |text: String| {
            div()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .child(text)
                .into_any_element()
        };
        let database = settings_card(theme)
            .child(setting_row(
                theme,
                "Anime metadata",
                "Details cached for offline use",
                value(meta),
            ))
            .child(setting_row(
                theme,
                "Image files",
                "Cached posters",
                value(images),
            ))
            .child(setting_row(
                theme,
                "Torrent files",
                "Torrents arrive in a later version",
                value(format!("0 files · {}", format_bytes(0))),
            ));

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(section_title(theme, "Anime list"))
            .child(tiles)
            .child(section_title(theme, "Score distribution"))
            .child(distribution)
            .child(section_title(theme, "Local database"))
            .child(database)
    }
}

#[cfg(test)]
mod tests {
    use super::dir_usage;

    #[test]
    fn dir_usage_counts_nested_files() {
        let dir = std::env::temp_dir().join(format!("seiton-stats-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.jpg"), [0u8; 10]).unwrap();
        std::fs::write(dir.join("sub").join("b.jpg"), [0u8; 5]).unwrap();
        assert_eq!(dir_usage(&dir), (2, 15));
        assert_eq!(dir_usage(&dir.join("missing")), (0, 0));
        std::fs::remove_dir_all(dir).ok();
    }
}
