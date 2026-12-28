//! Presentation state and layout helpers for Schedule cards (Design B3).
//!
//! Pure state mapping sits here so every state from `EpisodeDownload`, `WaitReason`,
//! `needs_pick`, library availability and watched progress can be unit-tested headlessly.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, Bounds, Div, ElementId, Hsla, IntoElement as _,
    ParentElement as _, Pixels, SharedString, Styled as _, canvas, div, fill, point, px, relative,
    size,
};
use seiton_player::resume::clock;
use seiton_torrent::ClientKind;
use seiton_ui::button::SplitTone;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::loader::spinner;
use seiton_ui::theme::{Theme, layout, wash, wash_level};
use seiton_ui::typography::{tabular, ui_size};

use crate::episode_downloads::{EpisodeDownload, WaitReason};

/// Upcoming episodes closer than this get the accent countdown and rail dot.
pub(crate) const SOON_SECS: i64 = 6 * 3600;

/// Colour role for a card's status line or icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CardTone {
    Normal,
    Faint,
    Accent,
    Warning,
    Danger,
}

impl CardTone {
    pub(super) fn color(self, theme: &Theme) -> Hsla {
        match self {
            Self::Normal => theme.text_muted,
            Self::Faint => theme.text_faint,
            Self::Accent => theme.accent,
            Self::Warning => theme.warning,
            Self::Danger => theme.danger,
        }
    }
}

/// Colour of a time-group's dot on the rail, ordered by priority so a group's dot is the max
/// across its cards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum RailDot {
    Faint = 0,
    Accent = 1,
    Warning = 2,
    Danger = 3,
}

impl RailDot {
    pub(super) fn color(self, theme: &Theme) -> Hsla {
        match self {
            Self::Faint => theme.text_faint,
            Self::Accent => theme.accent,
            Self::Warning => theme.warning,
            Self::Danger => theme.danger,
        }
    }
}

/// What the poster does and looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PosterMode {
    /// On disk, not watched: play ring at rest, click plays.
    PlayVisible,
    /// On disk, watched: play ring on hover only, click plays.
    PlayHover,
    /// Not on disk: no ring, click opens the anime.
    OpenAnime,
}

/// Fill style of the Row 3 download bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DlBarTone {
    Accent,
    Muted,
    Danger,
    Stale,
}

/// Row 3 download line. `None` leaves the 16 px slot empty.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum DlTrack {
    /// Moving indeterminate bar while an HTTP search request is in flight right now.
    Indeterminate,
    /// Empty 4 px track with no percentage text (On hold, Failed at 0%, waiting longer).
    Empty,
    /// Filled track with percentage text on the right.
    Bar {
        /// Bar fill width in `0.0..=1.0`.
        fill: f32,
        /// Whole percentage shown on the right (`0..=100`).
        pct: u32,
        tone: DlBarTone,
    },
}

/// Left side of Row 4.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StatusLine {
    pub(super) icon: Option<(Icon, CardTone, bool)>,
    pub(super) text: Option<SharedString>,
    pub(super) tone: CardTone,
}

/// What clicking the main half of the split button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SplitAction {
    /// Run `AppState::click_download` (best release, pause, resume, retry, start hold/client).
    ClickDownload,
    /// Open the small Releases popup right below this button ("Pick").
    Pick,
    /// Disabled main half.
    None,
}

/// Right side of Row 4. `None` hides the split button completely (States 16–19, Downloaded).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ButtonSpec {
    pub(crate) tone: SplitTone,
    pub(crate) glyph: Icon,
    pub(crate) label: Option<&'static str>,
    /// Names an icon-only main button; `None` when it has a label or is disabled.
    pub(crate) tooltip: Option<&'static str>,
    pub(crate) action: SplitAction,
}

/// Inputs to derive a card's visual state.
pub(crate) struct CardInput<'a> {
    pub(crate) file: bool,
    pub(crate) away: bool,
    pub(crate) aired: bool,
    pub(crate) watched: bool,
    pub(crate) resume: Option<(f64, f32)>,
    pub(crate) all: bool,
    pub(crate) on_list: bool,
    pub(crate) off: bool,
    pub(crate) needs_pick: bool,
    pub(crate) at: i64,
    pub(crate) now: i64,
    pub(crate) download: Option<&'a EpisodeDownload>,
}

/// Everything a 3-day or 7-day Schedule card needs to paint its state.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CardView {
    pub(super) quiet: bool,
    pub(super) upcoming_far: bool,
    pub(super) poster: PosterMode,
    pub(super) resume_bar: Option<f32>,
    pub(super) rail_dot: RailDot,
    pub(super) dl: Option<DlTrack>,
    pub(super) status: Option<StatusLine>,
    pub(crate) button: Option<ButtonSpec>,
}

/// Short speed and remaining time for an active download: `"2.4 MB/s · 3m left"`.
pub(super) fn format_running(download_speed: u64, eta: Option<i64>) -> SharedString {
    let speed = (download_speed > 0).then(|| {
        if download_speed >= 1_000_000 {
            format!("{:.1} MB/s", download_speed as f64 / 1_000_000.0)
        } else if download_speed >= 1_000 {
            format!("{} KB/s", download_speed / 1_000)
        } else {
            format!("{download_speed} B/s")
        }
    });
    let left = eta.filter(|&s| s > 0).map(|s| {
        if s >= 3600 {
            let h = s / 3600;
            let m = (s % 3600) / 60;
            if m == 0 {
                format!("{h}h left")
            } else {
                format!("{h}h {m}m left")
            }
        } else if s >= 60 {
            format!("{}m left", s / 60)
        } else {
            format!("{s}s left")
        }
    });
    match (speed, left) {
        (Some(s), Some(l)) => format!("{s} \u{b7} {l}").into(),
        (Some(s), None) => s.into(),
        (None, Some(l)) => l.into(),
        (None, None) => "Downloading".into(),
    }
}

/// Countdown for a queued retry backoff: `"Retry in 9m"`.
pub(in crate::pages) fn format_retry_in(next_at: i64, now: i64) -> SharedString {
    let secs = (next_at - now).max(60);
    if secs >= 3600 {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        if m == 0 {
            format!("Retry in {h}h").into()
        } else {
            format!("Retry in {h}h {m}m").into()
        }
    } else {
        format!("Retry in {}m", (secs + 59) / 60).into()
    }
}

fn pct_of(progress: f32) -> u32 {
    (progress.clamp(0.0, 1.0) * 100.0).floor() as u32
}

/// `client` is qBittorrent or Transmission: nothing else is ever offline.
fn client_offline_view(
    client: ClientKind,
    starting: bool,
    can_start: bool,
    progress: Option<f32>,
) -> CardView {
    let label: SharedString = if starting {
        format!("Starting {}", client.label()).into()
    } else {
        format!("{} offline", client.label()).into()
    };
    let dl = match progress {
        Some(p) => Some(DlTrack::Bar {
            fill: p.clamp(0.0, 1.0),
            pct: pct_of(p),
            tone: DlBarTone::Stale,
        }),
        None => Some(DlTrack::Empty),
    };
    let button = if can_start && !starting {
        ButtonSpec {
            tone: SplitTone::Amber,
            glyph: Icon::Play,
            label: Some("Start"),
            tooltip: None,
            action: SplitAction::ClickDownload,
        }
    } else {
        ButtonSpec {
            tone: SplitTone::DisabledMain,
            glyph: Icon::Download,
            label: None,
            tooltip: None,
            action: SplitAction::None,
        }
    };
    CardView {
        quiet: false,
        upcoming_far: false,
        poster: PosterMode::OpenAnime,
        resume_bar: None,
        rail_dot: RailDot::Warning,
        dl,
        status: Some(StatusLine {
            icon: Some((Icon::Warning, CardTone::Warning, false)),
            text: Some(label),
            tone: CardTone::Warning,
        }),
        button: Some(button),
    }
}

/// Derive the B3 card state strictly from the reviewed episode-download model and library facts.
pub(crate) fn card_view(input: &CardInput<'_>) -> CardView {
    let list_dot = if input.all && input.on_list {
        RailDot::Accent
    } else {
        RailDot::Faint
    };

    // States 16, 17, 19: on disk — never show a download button or chevron.
    if input.file {
        if input.watched {
            return CardView {
                quiet: true,
                upcoming_far: false,
                poster: PosterMode::PlayHover,
                resume_bar: None,
                rail_dot: list_dot,
                dl: None,
                status: Some(StatusLine {
                    icon: Some((Icon::Check, CardTone::Faint, false)),
                    text: Some("Watched".into()),
                    tone: CardTone::Faint,
                }),
                button: None,
            };
        }
        let (resume_bar, status) = match input.resume {
            Some((secs, frac)) => (
                Some(frac),
                Some(StatusLine {
                    icon: None,
                    text: Some(format!("Resume {}", clock(secs)).into()),
                    tone: CardTone::Normal,
                }),
            ),
            None => (None, None),
        };
        return CardView {
            quiet: false,
            upcoming_far: false,
            poster: PosterMode::PlayVisible,
            resume_bar,
            rail_dot: list_dot,
            dl: None,
            status,
            button: None,
        };
    }

    // State 18: file indexed on a disconnected drive — no download button or chevron.
    if input.away {
        return CardView {
            quiet: false,
            upcoming_far: false,
            poster: PosterMode::OpenAnime,
            resume_bar: None,
            rail_dot: list_dot,
            dl: None,
            status: Some(StatusLine {
                icon: Some((Icon::Offline, CardTone::Faint, false)),
                text: Some("Drive offline".into()),
                tone: CardTone::Faint,
            }),
            button: None,
        };
    }

    // Download / searching states from `EpisodeDownload`.
    if let Some(d) = input.download {
        return match d {
            // State 07 (active request): spinner + moving line + disabled spinner button.
            EpisodeDownload::Searching { active: true } => CardView {
                quiet: false,
                upcoming_far: false,
                poster: PosterMode::OpenAnime,
                resume_bar: None,
                rail_dot: RailDot::Accent,
                dl: Some(DlTrack::Indeterminate),
                status: Some(StatusLine {
                    icon: Some((Icon::Spinner, CardTone::Accent, true)),
                    text: Some("Searching".into()),
                    tone: CardTone::Normal,
                }),
                button: Some(ButtonSpec {
                    tone: SplitTone::DisabledMain,
                    glyph: Icon::Spinner,
                    label: None,
                    tooltip: None,
                    action: SplitAction::None,
                }),
            },
            // State 04/07 (followed between requests): stands still — no line, no spinner,
            // quiet download icon that searches now.
            EpisodeDownload::Searching { active: false } => CardView {
                quiet: false,
                upcoming_far: false,
                poster: PosterMode::OpenAnime,
                resume_bar: None,
                rail_dot: list_dot,
                dl: None,
                status: Some(StatusLine {
                    icon: None,
                    text: Some("Searching".into()),
                    tone: CardTone::Normal,
                }),
                button: Some(ButtonSpec {
                    tone: SplitTone::Quiet,
                    glyph: Icon::Download,
                    label: None,
                    tooltip: Some("Download"),
                    action: SplitAction::ClickDownload,
                }),
            },
            // State 08: Queued, or waiting on client / drive / retry backoff.
            EpisodeDownload::Waiting(WaitReason::Queued) => CardView {
                quiet: false,
                upcoming_far: false,
                poster: PosterMode::OpenAnime,
                resume_bar: None,
                rail_dot: RailDot::Accent,
                dl: Some(DlTrack::Bar {
                    fill: 0.04,
                    pct: 0,
                    tone: DlBarTone::Accent,
                }),
                status: Some(StatusLine {
                    icon: None,
                    text: Some("Queued".into()),
                    tone: CardTone::Normal,
                }),
                button: Some(ButtonSpec {
                    tone: SplitTone::DisabledMain,
                    glyph: Icon::Download,
                    label: None,
                    tooltip: None,
                    action: SplitAction::None,
                }),
            },
            EpisodeDownload::Waiting(WaitReason::ClientOffline {
                client,
                starting,
                can_start,
            }) => client_offline_view(*client, *starting, *can_start, None),
            EpisodeDownload::Waiting(WaitReason::DriveOffline(_)) => CardView {
                quiet: false,
                upcoming_far: false,
                poster: PosterMode::OpenAnime,
                resume_bar: None,
                rail_dot: RailDot::Warning,
                dl: Some(DlTrack::Empty),
                status: Some(StatusLine {
                    icon: Some((Icon::Offline, CardTone::Faint, false)),
                    text: Some("Drive offline".into()),
                    tone: CardTone::Faint,
                }),
                button: Some(ButtonSpec {
                    tone: SplitTone::DisabledMain,
                    glyph: Icon::Download,
                    label: None,
                    tooltip: None,
                    action: SplitAction::None,
                }),
            },
            // Backing off: the round arrow tries now instead of at the time shown.
            EpisodeDownload::Waiting(WaitReason::Retry { next_at, .. }) => CardView {
                quiet: false,
                upcoming_far: false,
                poster: PosterMode::OpenAnime,
                resume_bar: None,
                rail_dot: RailDot::Warning,
                dl: Some(DlTrack::Empty),
                status: Some(StatusLine {
                    icon: None,
                    text: Some(format_retry_in(*next_at, input.now)),
                    tone: CardTone::Normal,
                }),
                button: Some(ButtonSpec {
                    tone: SplitTone::Quiet,
                    glyph: Icon::Sync,
                    label: None,
                    tooltip: Some("Retry"),
                    action: SplitAction::ClickDownload,
                }),
            },
            // State 09: On hold.
            EpisodeDownload::Held(_) => CardView {
                quiet: false,
                upcoming_far: false,
                poster: PosterMode::OpenAnime,
                resume_bar: None,
                rail_dot: RailDot::Warning,
                dl: Some(DlTrack::Empty),
                status: Some(StatusLine {
                    icon: None,
                    text: Some("On hold".into()),
                    tone: CardTone::Warning,
                }),
                button: Some(ButtonSpec {
                    tone: SplitTone::Amber,
                    glyph: Icon::Download,
                    label: Some("Start"),
                    tooltip: None,
                    action: SplitAction::ClickDownload,
                }),
            },
            // State 10: Downloading.
            EpisodeDownload::Running {
                progress,
                paused: false,
                download_speed,
                eta,
                ..
            } => CardView {
                quiet: false,
                upcoming_far: false,
                poster: PosterMode::OpenAnime,
                resume_bar: None,
                rail_dot: RailDot::Accent,
                dl: Some(DlTrack::Bar {
                    fill: progress.clamp(0.0, 1.0),
                    pct: pct_of(*progress),
                    tone: DlBarTone::Accent,
                }),
                status: Some(StatusLine {
                    icon: None,
                    text: Some(format_running(*download_speed, *eta)),
                    tone: CardTone::Normal,
                }),
                button: Some(ButtonSpec {
                    tone: SplitTone::Quiet,
                    glyph: Icon::Pause,
                    label: None,
                    tooltip: Some("Pause"),
                    action: SplitAction::ClickDownload,
                }),
            },
            // State 11: Paused in the client — Resume with the play icon.
            EpisodeDownload::Running {
                progress,
                paused: true,
                ..
            } => CardView {
                quiet: false,
                upcoming_far: false,
                poster: PosterMode::OpenAnime,
                resume_bar: None,
                rail_dot: list_dot,
                dl: Some(DlTrack::Bar {
                    fill: progress.clamp(0.0, 1.0),
                    pct: pct_of(*progress),
                    tone: DlBarTone::Muted,
                }),
                status: Some(StatusLine {
                    icon: None,
                    text: Some("Paused".into()),
                    tone: CardTone::Normal,
                }),
                button: Some(ButtonSpec {
                    tone: SplitTone::Quiet,
                    glyph: Icon::Play,
                    label: Some("Resume"),
                    tooltip: None,
                    action: SplitAction::ClickDownload,
                }),
            },
            // State 12: Failed before anything came in — Retry with the round arrow.
            EpisodeDownload::Failed { reason, .. } => CardView {
                quiet: false,
                upcoming_far: false,
                poster: PosterMode::OpenAnime,
                resume_bar: None,
                rail_dot: RailDot::Danger,
                dl: Some(DlTrack::Empty),
                status: Some(StatusLine {
                    icon: None,
                    text: Some(reason.clone().unwrap_or_else(|| "Failed".into()).into()),
                    tone: CardTone::Danger,
                }),
                button: Some(ButtonSpec {
                    tone: SplitTone::Danger,
                    glyph: Icon::Sync,
                    label: Some("Retry"),
                    tooltip: None,
                    action: SplitAction::ClickDownload,
                }),
            },
            // State 13: Failed on the way — Resume with the play icon, goes on at progress%.
            EpisodeDownload::TransferFailed {
                progress, reason, ..
            } => CardView {
                quiet: false,
                upcoming_far: false,
                poster: PosterMode::OpenAnime,
                resume_bar: None,
                rail_dot: RailDot::Danger,
                dl: Some(DlTrack::Bar {
                    fill: progress.clamp(0.0, 1.0),
                    pct: pct_of(*progress),
                    tone: DlBarTone::Danger,
                }),
                status: Some(StatusLine {
                    icon: None,
                    text: Some(reason.clone().unwrap_or_else(|| "Failed".into()).into()),
                    tone: CardTone::Danger,
                }),
                button: Some(ButtonSpec {
                    tone: SplitTone::Danger,
                    glyph: Icon::Play,
                    label: Some("Resume"),
                    tooltip: None,
                    action: SplitAction::ClickDownload,
                }),
            },
            // State 14: Client unreachable (stale).
            EpisodeDownload::ClientOffline {
                client,
                starting,
                can_start,
                progress,
            } => client_offline_view(*client, *starting, *can_start, *progress),
            // State 15 is gone: a finished download inside the library goes on disk at once;
            // outside the library shows "Downloaded".
            EpisodeDownload::Downloaded | EpisodeDownload::Complete => CardView {
                quiet: false,
                upcoming_far: false,
                poster: PosterMode::OpenAnime,
                resume_bar: None,
                rail_dot: list_dot,
                dl: None,
                status: Some(StatusLine {
                    icon: None,
                    text: Some("Downloaded".into()),
                    tone: CardTone::Normal,
                }),
                button: None,
            },
        };
    }

    // States 01, 02, 03: Still to air.
    if !input.aired {
        let soon = input.at - input.now < SOON_SECS;
        return CardView {
            quiet: false,
            upcoming_far: !soon,
            poster: PosterMode::OpenAnime,
            resume_bar: None,
            rail_dot: if soon { RailDot::Accent } else { list_dot },
            dl: None,
            status: input.off.then_some(StatusLine {
                icon: Some((Icon::DownloadOff, CardTone::Faint, false)),
                text: None,
                tone: CardTone::Faint,
            }),
            button: Some(ButtonSpec {
                tone: SplitTone::DisabledMain,
                glyph: Icon::Download,
                label: None,
                tooltip: None,
                action: SplitAction::None,
            }),
        };
    }

    // State 06: Out, no sure fit — pick release.
    if input.needs_pick {
        return CardView {
            quiet: false,
            upcoming_far: false,
            poster: PosterMode::OpenAnime,
            resume_bar: None,
            rail_dot: RailDot::Warning,
            dl: None,
            status: Some(StatusLine {
                icon: None,
                text: Some("No match".into()),
                tone: CardTone::Warning,
            }),
            button: Some(ButtonSpec {
                tone: SplitTone::Amber,
                glyph: Icon::Download,
                label: Some("Pick"),
                tooltip: None,
                action: SplitAction::Pick,
            }),
        };
    }

    // State 20: Watched, no file — quiet download icon.
    if input.watched {
        return CardView {
            quiet: true,
            upcoming_far: false,
            poster: PosterMode::OpenAnime,
            resume_bar: None,
            rail_dot: list_dot,
            dl: None,
            status: Some(StatusLine {
                icon: Some((Icon::Check, CardTone::Faint, false)),
                text: Some("Watched".into()),
                tone: CardTone::Faint,
            }),
            button: Some(ButtonSpec {
                tone: SplitTone::Quiet,
                glyph: Icon::Download,
                label: None,
                tooltip: Some("Download"),
                action: SplitAction::ClickDownload,
            }),
        };
    }

    // State 24a: All airing, not on list — quiet card, quiet icon-only download button.
    if input.all && !input.on_list {
        return CardView {
            quiet: true,
            upcoming_far: false,
            poster: PosterMode::OpenAnime,
            resume_bar: None,
            rail_dot: RailDot::Faint,
            dl: None,
            status: None,
            button: Some(ButtonSpec {
                tone: SplitTone::Quiet,
                glyph: Icon::Download,
                label: None,
                tooltip: Some("Download"),
                action: SplitAction::ClickDownload,
            }),
        };
    }

    // States 05, 21, 22, 23a, 23b, 24b: Out, not looked for — primary "Download".
    CardView {
        quiet: false,
        upcoming_far: false,
        poster: PosterMode::OpenAnime,
        resume_bar: None,
        rail_dot: list_dot,
        dl: None,
        status: input.off.then_some(StatusLine {
            icon: Some((Icon::DownloadOff, CardTone::Faint, false)),
            text: None,
            tone: CardTone::Faint,
        }),
        button: Some(ButtonSpec {
            tone: SplitTone::Primary,
            glyph: Icon::Download,
            label: Some("Download"),
            tooltip: None,
            action: SplitAction::ClickDownload,
        }),
    }
}

/// Left optical trim (px) so a 14 px status icon's drawn stroke aligns flush with text above it.
fn status_icon_trim(glyph: Icon) -> f32 {
    match glyph {
        Icon::DownloadOff | Icon::Check => -2.0,
        Icon::Warning | Icon::Offline | Icon::Spinner => -1.0,
        _ => 0.0,
    }
}

/// Render the left-hand status element (icon + optional truncated tabular text).
pub(super) fn render_status(theme: &Theme, id: ElementId, status: Option<&StatusLine>) -> Div {
    let mut row = div()
        .flex_1()
        .min_w_0()
        .h(px(18.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout::SPACE_XS_SM))
        .overflow_hidden()
        .text_size(ui_size(layout::TEXT_SMALL));
    let Some(st) = status else {
        return row;
    };
    if let Some((glyph, tone, spin)) = st.icon {
        let color = tone.color(theme);
        let trim = status_icon_trim(glyph);
        let el: AnyElement = if spin {
            spinner(id, 14.0, color).into_any_element()
        } else {
            icon(glyph)
                .size(px(14.0))
                .text_color(color)
                .into_any_element()
        };
        row = row.child(div().flex_none().ml(px(trim)).child(el));
    }
    if let Some(text) = &st.text {
        row = row.child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_features(tabular())
                .text_color(st.tone.color(theme))
                .child(text.clone()),
        );
    }
    row
}

/// Dashed stale bar painted directly on a canvas so dashes stay crisp at any width.
fn stale_track(theme: &Theme, progress: f32) -> AnyElement {
    let track_a = wash(wash_level::PRESSED);
    let fill_a = theme.text_faint.opacity(0.6);
    let frac = progress.clamp(0.0, 1.0);
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let x0 = f32::from(bounds.origin.x);
            let y0 = f32::from(bounds.origin.y);
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let fill_w = w * frac;
            let mut x = 0.0_f32;
            while x < w {
                let dash_w = 6.0_f32.min(w - x);
                let color = if x < fill_w { fill_a } else { track_a };
                window.paint_quad(
                    fill(
                        Bounds::new(point(px(x0 + x), px(y0)), size(px(dash_w), px(h))),
                        color,
                    )
                    .corner_radii(px(h / 2.0)),
                );
                x += 10.0;
            }
        },
    )
    .flex_1()
    .min_w_0()
    .h(px(4.0))
    .into_any_element()
}

/// Render Row 3: the 16 px download line slot (empty when `track` is `None`).
pub(super) fn render_dl_row(theme: &Theme, anim_id: ElementId, track: Option<DlTrack>) -> Div {
    let row = div()
        .h(px(16.0))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout::SPACE_SM));
    let Some(track) = track else {
        return row;
    };
    let track_bg = wash(wash_level::PRESSED);
    match track {
        DlTrack::Indeterminate => {
            let accent = theme.accent;
            let bar = div()
                .flex_1()
                .min_w_0()
                .h(px(4.0))
                .rounded_full()
                .bg(track_bg)
                .overflow_hidden()
                .relative()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .w(relative(0.34))
                        .rounded_full()
                        .bg(accent)
                        .with_animation(
                            anim_id,
                            Animation::new(Duration::from_millis(1200)).repeat(),
                            |el, t| {
                                // Smooth back-and-forth sweep across the track.
                                let pos = if t < 0.5 { t * 2.0 } else { (1.0 - t) * 2.0 };
                                el.left(relative(pos * 0.66))
                            },
                        ),
                );
            row.child(bar)
        }
        DlTrack::Empty => row.child(
            div()
                .flex_1()
                .min_w_0()
                .h(px(4.0))
                .rounded_full()
                .bg(track_bg),
        ),
        DlTrack::Bar { fill, pct, tone } => {
            let (bar, pct_color): (AnyElement, Hsla) = match tone {
                DlBarTone::Stale => (stale_track(theme, fill), theme.text_faint),
                _ => {
                    let fill_color = match tone {
                        DlBarTone::Accent => theme.accent,
                        DlBarTone::Muted => theme.text_faint,
                        DlBarTone::Danger => theme.danger,
                        DlBarTone::Stale => unreachable!(),
                    };
                    let pct_color = match tone {
                        DlBarTone::Danger => theme.danger,
                        _ => theme.text_muted,
                    };
                    let el = div()
                        .flex_1()
                        .min_w_0()
                        .h(px(4.0))
                        .rounded_full()
                        .bg(track_bg)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(relative(fill.clamp(0.0, 1.0)))
                                .rounded_full()
                                .bg(fill_color),
                        )
                        .into_any_element();
                    (el, pct_color)
                }
            };
            row.child(bar).child(
                div()
                    .flex_none()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .font_features(tabular())
                    .text_color(pct_color)
                    .child(format!("{pct}%")),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn base() -> CardInput<'static> {
        CardInput {
            file: false,
            away: false,
            aired: true,
            watched: false,
            resume: None,
            all: false,
            on_list: true,
            off: false,
            needs_pick: false,
            at: 1_000,
            now: 2_000,
            download: None,
        }
    }

    #[test]
    fn states_01_to_03_still_to_air() {
        let mut i = base();
        i.aired = false;
        i.at = i.now + 86_400;
        let v1 = card_view(&i);
        assert!(v1.upcoming_far);
        assert_eq!(v1.rail_dot, RailDot::Faint);
        assert_eq!(v1.button.as_ref().unwrap().tone, SplitTone::DisabledMain);
        assert!(v1.dl.is_none());

        i.at = i.now + 3_600;
        let v2 = card_view(&i);
        assert!(!v2.upcoming_far);
        assert_eq!(v2.rail_dot, RailDot::Accent);

        i.off = true;
        let v3 = card_view(&i);
        assert_eq!(
            v3.status.as_ref().unwrap().icon,
            Some((Icon::DownloadOff, CardTone::Faint, false))
        );
    }

    #[test]
    fn states_04_and_07_searching_active_vs_idle() {
        let mut i = base();
        let active = EpisodeDownload::Searching { active: true };
        i.download = Some(&active);
        let v_act = card_view(&i);
        assert_eq!(v_act.dl, Some(DlTrack::Indeterminate));
        assert_eq!(
            v_act.status.as_ref().unwrap().text.as_deref(),
            Some("Searching")
        );
        assert_eq!(
            v_act.status.as_ref().unwrap().icon,
            Some((Icon::Spinner, CardTone::Accent, true))
        );
        assert_eq!(v_act.button.as_ref().unwrap().tone, SplitTone::DisabledMain);

        let idle = EpisodeDownload::Searching { active: false };
        i.download = Some(&idle);
        let v_idle = card_view(&i);
        assert!(v_idle.dl.is_none(), "between requests nothing animates");
        assert!(v_idle.status.as_ref().unwrap().icon.is_none());
        assert_eq!(
            v_idle.status.as_ref().unwrap().text.as_deref(),
            Some("Searching")
        );
        assert_eq!(v_idle.button.as_ref().unwrap().tone, SplitTone::Quiet);
        assert_eq!(v_idle.button.as_ref().unwrap().label, None);
        assert_eq!(
            v_idle.button.as_ref().unwrap().action,
            SplitAction::ClickDownload
        );
    }

    #[test]
    fn states_05_and_06_download_and_pick() {
        let mut i = base();
        i.off = true;
        let v5 = card_view(&i);
        assert_eq!(v5.button.as_ref().unwrap().tone, SplitTone::Primary);
        assert_eq!(v5.button.as_ref().unwrap().label, Some("Download"));
        assert_eq!(
            v5.status.as_ref().unwrap().icon,
            Some((Icon::DownloadOff, CardTone::Faint, false))
        );

        i.off = false;
        i.needs_pick = true;
        let v6 = card_view(&i);
        assert_eq!(v6.rail_dot, RailDot::Warning);
        assert_eq!(
            v6.status.as_ref().unwrap().text.as_deref(),
            Some("No match")
        );
        assert_eq!(v6.button.as_ref().unwrap().tone, SplitTone::Amber);
        assert_eq!(v6.button.as_ref().unwrap().label, Some("Pick"));
        assert_eq!(v6.button.as_ref().unwrap().action, SplitAction::Pick);
    }

    #[test]
    fn state_08_queued_and_wait_reasons() {
        let mut i = base();
        let q = EpisodeDownload::Waiting(WaitReason::Queued);
        i.download = Some(&q);
        assert_eq!(
            card_view(&i).status.unwrap().text.as_deref(),
            Some("Queued")
        );

        let offline = EpisodeDownload::Waiting(WaitReason::ClientOffline {
            client: ClientKind::QBittorrent,
            starting: false,
            can_start: true,
        });
        i.download = Some(&offline);
        assert_eq!(
            card_view(&i).status.unwrap().text.as_deref(),
            Some("qBittorrent offline")
        );

        let drive = EpisodeDownload::Waiting(WaitReason::DriveOffline(PathBuf::from("/mnt/d")));
        i.download = Some(&drive);
        assert_eq!(
            card_view(&i).status.unwrap().text.as_deref(),
            Some("Drive offline")
        );

        let retry = EpisodeDownload::Waiting(WaitReason::Retry {
            job: 1,
            reason: None,
            next_at: i.now + 540,
        });
        i.download = Some(&retry);
        assert_eq!(
            card_view(&i).status.unwrap().text.as_deref(),
            Some("Retry in 9m")
        );
        let button = card_view(&i).button.unwrap();
        assert_eq!(button.tooltip, Some("Retry"));
        assert_eq!(button.action, SplitAction::ClickDownload);
    }

    #[test]
    fn a_disabled_button_has_no_tooltip() {
        let waits = [
            EpisodeDownload::Searching { active: true },
            EpisodeDownload::Waiting(WaitReason::Queued),
            EpisodeDownload::Waiting(WaitReason::DriveOffline(PathBuf::from("/mnt/d"))),
            EpisodeDownload::ClientOffline {
                client: ClientKind::QBittorrent,
                starting: false,
                can_start: false,
                progress: None,
            },
        ];
        let mut not_aired = base();
        not_aired.aired = false;
        let downloads = waits.iter().map(|d| CardInput {
            download: Some(d),
            ..base()
        });
        for input in downloads.chain([not_aired]) {
            let button = card_view(&input).button.unwrap();
            assert_eq!(button.tone, SplitTone::DisabledMain);
            assert_eq!(button.tooltip, None);
            assert_eq!(button.label, None);
        }
    }

    #[test]
    fn states_09_to_15_downloads() {
        let mut i = base();

        // 09 On hold
        let held = EpisodeDownload::Held(1);
        i.download = Some(&held);
        let v9 = card_view(&i);
        assert_eq!(v9.status.as_ref().unwrap().text.as_deref(), Some("On hold"));
        assert_eq!(v9.button.as_ref().unwrap().label, Some("Start"));

        // 10 Downloading
        let run = EpisodeDownload::Running {
            progress: 0.62,
            paused: false,
            download_speed: 2_400_000,
            eta: Some(180),
            client: ClientKind::QBittorrent,
            hash: "h".into(),
        };
        i.download = Some(&run);
        let v10 = card_view(&i);
        assert_eq!(
            v10.status.as_ref().unwrap().text.as_deref(),
            Some("2.4 MB/s \u{b7} 3m left")
        );
        assert_eq!(v10.button.as_ref().unwrap().glyph, Icon::Pause);

        // 11 Paused — play icon
        let paused = EpisodeDownload::Running {
            progress: 0.62,
            paused: true,
            download_speed: 0,
            eta: None,
            client: ClientKind::QBittorrent,
            hash: "h".into(),
        };
        i.download = Some(&paused);
        let v11 = card_view(&i);
        assert_eq!(v11.button.as_ref().unwrap().glyph, Icon::Play);
        assert_eq!(v11.button.as_ref().unwrap().label, Some("Resume"));

        // 12 Failed at 0% — round arrow Retry
        let fail0 = EpisodeDownload::Failed {
            job: 1,
            reason: Some("Disk full".into()),
        };
        i.download = Some(&fail0);
        let v12 = card_view(&i);
        assert_eq!(v12.dl, Some(DlTrack::Empty));
        assert_eq!(v12.button.as_ref().unwrap().glyph, Icon::Sync);
        assert_eq!(v12.button.as_ref().unwrap().label, Some("Retry"));

        // 13 Failed at 62% — play icon Resume
        let fail62 = EpisodeDownload::TransferFailed {
            progress: 0.62,
            reason: Some("Disk full".into()),
            client: ClientKind::QBittorrent,
            hash: "h".into(),
        };
        i.download = Some(&fail62);
        let v13 = card_view(&i);
        assert_eq!(v13.button.as_ref().unwrap().glyph, Icon::Play);
        assert_eq!(v13.button.as_ref().unwrap().label, Some("Resume"));
        assert_eq!(
            v13.dl,
            Some(DlTrack::Bar {
                fill: 0.62,
                pct: 62,
                tone: DlBarTone::Danger
            })
        );

        // 14 Client offline — names the client, never "client"
        let off = EpisodeDownload::ClientOffline {
            client: ClientKind::Transmission,
            starting: false,
            can_start: false,
            progress: Some(0.62),
        };
        i.download = Some(&off);
        let v14 = card_view(&i);
        assert_eq!(
            v14.status.as_ref().unwrap().text.as_deref(),
            Some("Transmission offline")
        );

        // 15 Downloaded outside library
        let done = EpisodeDownload::Downloaded;
        i.download = Some(&done);
        let v15 = card_view(&i);
        assert_eq!(
            v15.status.as_ref().unwrap().text.as_deref(),
            Some("Downloaded")
        );
        assert!(v15.button.is_none());
    }

    #[test]
    fn states_16_to_20_and_24_disk_watched_and_all_airing() {
        // 16 On disk, not watched: no button at all.
        let mut i = base();
        i.file = true;
        let v16 = card_view(&i);
        assert!(v16.button.is_none());
        assert_eq!(v16.poster, PosterMode::PlayVisible);

        // 17 On disk, partial: resume bar + Resume 14:20, no button.
        i.resume = Some((860.0, 0.58));
        let v17 = card_view(&i);
        assert!(v17.button.is_none());
        assert_eq!(v17.resume_bar, Some(0.58));
        assert_eq!(
            v17.status.as_ref().unwrap().text.as_deref(),
            Some("Resume 14:20")
        );

        // 19 Watched, file on disk: no button, hover play ring.
        i.watched = true;
        let v19 = card_view(&i);
        assert!(v19.button.is_none());
        assert_eq!(v19.poster, PosterMode::PlayHover);
        assert!(v19.quiet);

        // 18 Disconnected drive: no button, Drive offline.
        i.file = false;
        i.watched = false;
        i.away = true;
        let v18 = card_view(&i);
        assert!(v18.button.is_none());
        assert_eq!(
            v18.status.as_ref().unwrap().text.as_deref(),
            Some("Drive offline")
        );

        // 20 Watched, no file: quiet download icon.
        i.away = false;
        i.watched = true;
        let v20 = card_view(&i);
        assert!(v20.quiet);
        assert_eq!(v20.button.as_ref().unwrap().tone, SplitTone::Quiet);
        assert_eq!(v20.button.as_ref().unwrap().label, None);

        // 24a All airing, not on list: quiet card + quiet download icon.
        i.watched = false;
        i.all = true;
        i.on_list = false;
        let v24a = card_view(&i);
        assert!(v24a.quiet);
        assert_eq!(v24a.button.as_ref().unwrap().tone, SplitTone::Quiet);
        assert_eq!(v24a.button.as_ref().unwrap().label, None);
    }
}
