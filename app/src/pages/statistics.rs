//! Statistics page (STAT-01..03): list totals, score distribution and local data sizes.
//! List numbers are computed from the in-memory rows on every render (cheap); the image
//! cache is measured on a background thread when the page opens or on F5. The page is its own
//! view (#299).

use std::path::Path;

use gpui::{
    Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    linear_color_stop, linear_gradient, prelude::FluentBuilder as _, px, relative,
};
use seiton_core::stats::{
    ListStats, SCORE_BUCKETS, distribution_labels, format_bytes, format_deviation,
    format_long_duration, format_mean_score, format_short_duration,
};
use seiton_core::{ListGroup, ScoreFormat};
use seiton_store::CacheKind;
use seiton_ui::anime::{group_color, status_dot};
use seiton_ui::clip;
use seiton_ui::theme::{Theme, ink, layout};
use seiton_ui::typography::{MONO_FONT, ui_size};

use super::settings::{setting_row, settings_card};
use super::{scrolled_page, section_title};
use crate::nav::Page;
use crate::state::{AppState, OrLog};

const BAR_MAX_H: f32 = 140.0;
/// Room under the plot for the bucket labels, where the gridlines start counting.
const AXIS_H: f32 = 21.0;

/// The list by status as one strip with its legend, in the status colours the list itself
/// uses, the same segmented-progress idea as the Library's episode strips.
fn group_strip(theme: &Theme, total_label: String, by_group: &[usize; 5]) -> Div {
    let total = by_group.iter().sum::<usize>().max(1) as f32;
    let shown = || ListGroup::ALL.iter().zip(by_group).filter(|(_, n)| **n > 0);
    div()
        .flex()
        .flex_col()
        .gap(px(layout::SPACE_MD))
        .p(px(layout::SPACE_LG))
        .rounded(px(layout::PANEL_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_card)
        .child(
            div()
                .flex()
                .flex_row()
                .items_baseline()
                .gap(px(layout::SPACE_SM))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_DISPLAY))
                        .font_family(MONO_FONT)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(total_label),
                )
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_BODY))
                        .text_color(theme.text_muted)
                        .child("anime"),
                ),
        )
        .child(
            div()
                .h(px(8.0))
                .w_full()
                .flex()
                .flex_row()
                .rounded_full()
                .overflow_hidden()
                .bg(ink(0.06))
                .children(shown().enumerate().map(|(i, (g, n))| {
                    let count = shown().count();
                    clip::pill_segment(div(), i, count)
                        .h_full()
                        .w(relative(*n as f32 / total))
                        .when(i + 1 < count, |el| el.border_r_1())
                        .border_color(theme.surface_card)
                        // Paused and Planning share a grey; Planning is lighter here, as it is
                        // a ring where the list draws its dot.
                        .bg(
                            group_color(theme, *g, false).opacity(if *g == ListGroup::Planning {
                                0.65
                            } else {
                                1.0
                            }),
                        )
                })),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap_x(px(layout::SPACE_LG))
                .gap_y(px(layout::SPACE_XS))
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .children(shown().map(|(g, n)| {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(status_dot(theme, *g, false))
                        .child(format!("{n} {}", g.name().to_lowercase()))
                })),
        )
}

/// Measured local data (STAT-03).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalData {
    pub image_files: u64,
    pub image_bytes: u64,
    pub metadata_rows: u64,
    pub metadata_bytes: u64,
    pub torrent_files: u64,
    pub torrent_bytes: u64,
}

/// The Statistics page as its own view (#299, like Torrents in #126).
pub struct StatisticsPage {
    state: Entity<AppState>,
    /// The Shell's page scroll, shared so its Back/Forward scroll restore (UX.md N3) covers
    /// this page.
    scroll: ScrollHandle,
    /// The last measurement (STAT-03).
    local: Option<LocalData>,
    /// A measurement is running.
    busy: bool,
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

/// `6 d 16 h` as `6d 16h`: a monospaced space is a full cell wide and would split the figure.
fn tight(duration: String) -> String {
    duration
        .replace(" d", "d")
        .replace(" h", "h")
        .replace(" min", "m")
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
            // Keep KPI labels and figures single-line in narrow 5-column grids (#348).
            div()
                .truncate()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .child(SharedString::from(label.to_string())),
        )
        .child(
            div()
                .id(SharedString::from(format!("stat-{label}")))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(ui_size(layout::TEXT_DISPLAY))
                .font_family(MONO_FONT)
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(value)
                .when_some(full, |el, full| {
                    el.tooltip(seiton_ui::dialog::text_tooltip(full))
                }),
        );
    if let Some(h) = hint {
        el = el.child(
            div()
                .truncate()
                .text_size(ui_size(layout::TEXT_TINY))
                .text_color(theme.text_faint)
                .child(h),
        );
    }
    el
}

/// STAT-01: list totals. The list total itself leads as its own band ([`group_strip`]), so
/// these can all be the same height.
fn total_tiles(theme: &Theme, format: ScoreFormat, stats: &ListStats) -> Div {
    div()
        .grid()
        .grid_cols(5)
        .gap(px(12.0))
        .child(stat_tile(
            theme,
            "Episodes watched",
            stats.episodes_watched.to_string(),
            None,
        ))
        .child(stat_tile_full(
            theme,
            "Watch time",
            tight(format_short_duration(stats.minutes_watched)),
            Some(format_long_duration(stats.minutes_watched)),
            None,
        ))
        .child(stat_tile_full(
            theme,
            "Time remaining",
            tight(format_short_duration(stats.minutes_planned)),
            Some(format_long_duration(stats.minutes_planned)),
            None,
        ))
        .child(stat_tile(
            theme,
            "Mean score",
            format_mean_score(format, stats, "-"),
            (stats.scored > 0).then(|| format!("{} scored", stats.scored)),
        ))
        .child(stat_tile(
            theme,
            "Standard deviation",
            format_deviation(format, stats, "-"),
            None,
        ))
}

/// STAT-02: score distribution, labels in the user's format.
fn score_distribution(theme: &Theme, format: ScoreFormat, stats: &ListStats) -> Div {
    let labels = distribution_labels(format);
    let ratios = stats.distribution_ratios();
    let peak = stats.distribution.iter().copied().max().unwrap_or(0);
    let mut bars = div()
        .relative()
        .h(px(BAR_MAX_H + 44.0))
        .children([0.25_f32, 0.5, 0.75, 1.0].map(|f| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(AXIS_H + BAR_MAX_H * f))
                .h(px(1.0))
                .bg(ink(0.05))
        }))
        // The baseline the bars stand on.
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(AXIS_H))
                .h(px(1.0))
                .bg(ink(0.16)),
        )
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
                        .font_family(MONO_FONT)
                        .text_color(theme.text)
                        // Empty buckets stay quiet: no column of zeros.
                        .child(if n > 0 {
                            n.to_string()
                        } else {
                            " ".to_string()
                        }),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(h))
                        .rounded_t(px(layout::RADIUS_SM))
                        .map(|el| {
                            if n > 0 {
                                let top = theme.accent_strong;
                                let foot = top.opacity(if n == peak { 0.8 } else { 0.55 });
                                el.bg(linear_gradient(
                                    180.0,
                                    linear_color_stop(
                                        top.opacity(if n == peak { 1.0 } else { 0.85 }),
                                        0.0,
                                    ),
                                    linear_color_stop(foot, 1.0),
                                ))
                            } else {
                                el.bg(ink(0.06))
                            }
                        }),
                )
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_muted)
                        .truncate()
                        .child(labels[i].clone()),
                ),
        );
    }
    settings_card(theme)
        .p(px(16.0))
        .child(if stats.scored == 0 {
            div()
                .text_size(ui_size(layout::TEXT_BODY))
                .text_color(theme.text_muted)
                .child("No scores yet")
                .into_any_element()
        } else {
            bars.into_any_element()
        })
}

/// STAT-03: local database.
fn local_database(theme: &Theme, local: Option<LocalData>) -> Div {
    let measuring = || "Measuring\u{2026}".to_string();
    let meta = local.map_or_else(measuring, |l| {
        format!(
            "{} anime · {}",
            l.metadata_rows,
            format_bytes(l.metadata_bytes)
        )
    });
    let images = local.map_or_else(measuring, |l| {
        let word = if l.image_files == 1 { "file" } else { "files" };
        format!("{} {word} · {}", l.image_files, format_bytes(l.image_bytes))
    });
    let torrents = local.map_or_else(measuring, |l| {
        let word = if l.torrent_files == 1 {
            "file"
        } else {
            "files"
        };
        format!(
            "{} {word} · {}",
            l.torrent_files,
            format_bytes(l.torrent_bytes)
        )
    });
    let value = |text: String| {
        div()
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_muted)
            .child(text)
            .into_any_element()
    };
    settings_card(theme)
        .child(setting_row(theme, "Anime metadata", "", value(meta)))
        .child(setting_row(theme, "Image files", "", value(images)))
        .child(setting_row(theme, "Torrent files", "", value(torrents)))
}

impl StatisticsPage {
    pub fn new(state: Entity<AppState>, scroll: ScrollHandle, cx: &mut Context<Self>) -> Self {
        // The totals follow the list and the score format.
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        Self {
            state,
            scroll,
            local: None,
            busy: false,
        }
    }

    /// Measure the image cache and metadata off the UI thread.
    pub(crate) fn measure(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let services = self.state.read(cx).services.clone();
        let task = cx.background_executor().spawn(async move {
            let (image_files, image_bytes) = dir_usage(&services.dirs.images_dir());
            let meta = services
                .store
                .cache_size(CacheKind::Metadata)
                .or_log("the cache size");
            let (torrent_files, torrent_bytes) = services.torrents.cache_stats().torrent_files;
            LocalData {
                image_files,
                image_bytes,
                metadata_rows: meta.rows,
                metadata_bytes: meta.bytes,
                torrent_files: torrent_files as u64,
                torrent_bytes,
            }
        });
        cx.spawn(async move |this, cx| {
            let local = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.local = Some(local);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Everything under the page title.
    fn body(&self, theme: &Theme, cx: &Context<Self>) -> Div {
        let state = self.state.read(cx);
        let format = state.score_format();
        let stats = ListStats::compute(state.rows.iter().map(|r| (&r.entry, &r.anime)));
        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(section_title(theme, "Anime list"))
            .child(group_strip(
                theme,
                stats.anime_count.to_string(),
                &stats.by_group,
            ))
            .child(total_tiles(theme, format, &stats))
            .child(section_title(theme, "Score distribution"))
            .child(score_distribution(theme, format, &stats))
            .child(section_title(theme, "Local storage"))
            .child(local_database(theme, self.local))
    }
}

impl Render for StatisticsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let body = self.body(&theme, cx);
        scrolled_page(&theme, Page::Statistics.title(), &self.scroll, body)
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
