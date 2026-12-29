//! Pure data types and helpers for the built-in libmpv player (#406, #409).

use std::sync::{Arc, Mutex};

/// Kind of media track reported by libmpv's `track-list`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrackKind {
    Video,
    Audio,
    Sub,
}

/// One audio, subtitle or video track in the open file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub id: i64,
    pub kind: TrackKind,
    pub title: Option<String>,
    pub lang: Option<String>,
    pub codec: Option<String>,
    pub selected: bool,
    pub default: bool,
    pub forced: bool,
    pub external: bool,
}

impl Track {
    /// Short label shown in the tracks menu (#409).
    pub fn display_label(&self) -> String {
        let lang = self.lang.as_deref().map(lang_name);
        match (self.title.as_deref().filter(|s| !s.is_empty()), lang) {
            (Some(title), Some(lang))
                if !title
                    .to_ascii_lowercase()
                    .contains(&lang.to_ascii_lowercase()) =>
            {
                format!("{lang} · {title}")
            }
            (Some(title), _) => title.to_string(),
            (None, Some(lang)) => lang.to_string(),
            (None, None) => format!("Track {}", self.id),
        }
    }
}

/// One chapter marker in the open file (for the seek bar, #408).
#[derive(Clone, Debug, PartialEq)]
pub struct Chapter {
    pub title: String,
    pub time: f64,
}

/// Remembered subtitle or audio choice for an anime (#409).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackPreference {
    pub lang: Option<String>,
    pub title: Option<String>,
    /// Subtitles explicitly turned off.
    pub disabled: bool,
}

impl TrackPreference {
    pub fn from_track(track: &Track) -> Self {
        Self {
            lang: track.lang.clone(),
            title: track.title.clone(),
            disabled: false,
        }
    }

    pub fn off() -> Self {
        Self {
            lang: None,
            title: None,
            disabled: true,
        }
    }
}

/// One decoded video frame in tightly packed BGRA8 format (matching gpui's `RenderImage`).
#[derive(Clone, Debug)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub bytes: Arc<Vec<u8>>,
    pub seq: u64,
}

/// Thread-safe slot holding the most recent video frame produced by the player thread.
#[derive(Clone, Default)]
pub struct SharedFrame {
    inner: Arc<Mutex<Option<VideoFrame>>>,
}

impl SharedFrame {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn store(&self, frame: VideoFrame) {
        if let Ok(mut guard) = self.inner.lock() {
            *guard = Some(frame);
        }
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            *guard = None;
        }
    }

    pub fn latest(&self) -> Option<VideoFrame> {
        self.inner.lock().ok().and_then(|g| g.clone())
    }

    /// Take the frame out, so its pixels (8 MB at 1080p) are handed on instead of copied.
    pub fn take(&self) -> Option<VideoFrame> {
        self.inner.lock().ok().and_then(|mut g| g.take())
    }
}

/// Normalize ISO 639-1/2 language codes so `en` and `eng` or `ja` and `jpn` match (#409).
fn normalize_lang(code: &str) -> &str {
    match code.trim().to_ascii_lowercase().as_str() {
        "en" | "eng" => "eng",
        "ja" | "jpn" | "jp" => "jpn",
        "es" | "spa" => "spa",
        "fr" | "fre" | "fra" => "fra",
        "de" | "ger" | "deu" => "deu",
        "it" | "ita" => "ita",
        "pt" | "por" => "por",
        "ru" | "rus" => "rus",
        "zh" | "chi" | "zho" => "zho",
        "ko" | "kor" => "kor",
        "ar" | "ara" => "ara",
        "nl" | "dut" | "nld" => "nld",
        "pl" | "pol" => "pol",
        _ => code.trim(),
    }
}

fn lang_name(code: &str) -> &'static str {
    match normalize_lang(code) {
        "eng" => "English",
        "jpn" => "Japanese",
        "spa" => "Spanish",
        "fra" => "French",
        "deu" => "German",
        "ita" => "Italian",
        "por" => "Portuguese",
        "rus" => "Russian",
        "zho" => "Chinese",
        "kor" => "Korean",
        "ara" => "Arabic",
        "nld" => "Dutch",
        "pol" => "Polish",
        _ => "Unknown",
    }
}

/// Choose the track of `kind` matching `pref`.
///
/// Returns `Some(None)` to explicitly disable subtitles, `Some(Some(id))` to select a track, or
/// `None` when nothing in `tracks` matches (leaving libmpv's default selection in place).
pub fn pick_track(
    tracks: &[Track],
    kind: TrackKind,
    pref: &TrackPreference,
) -> Option<Option<i64>> {
    if pref.disabled {
        return (kind == TrackKind::Sub).then_some(None);
    }
    let candidates: Vec<&Track> = tracks.iter().filter(|t| t.kind == kind).collect();
    if candidates.is_empty() {
        return None;
    }
    let pref_lang = pref.lang.as_deref().map(normalize_lang);
    let pref_title = pref
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // 1. Exact title + language match.
    if let (Some(title), Some(lang)) = (pref_title, pref_lang)
        && let Some(t) = candidates.iter().find(|t| {
            t.title
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(title))
                && t.lang
                    .as_deref()
                    .is_some_and(|l| normalize_lang(l).eq_ignore_ascii_case(lang))
        })
    {
        return Some(Some(t.id));
    }
    // 2. Title match.
    if let Some(title) = pref_title
        && let Some(t) = candidates.iter().find(|t| {
            t.title
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(title))
        })
    {
        return Some(Some(t.id));
    }
    // 3. Language match (preferring non-forced default tracks).
    if let Some(lang) = pref_lang {
        let mut by_lang: Vec<&Track> = candidates
            .into_iter()
            .filter(|t| {
                t.lang
                    .as_deref()
                    .is_some_and(|l| normalize_lang(l).eq_ignore_ascii_case(lang))
            })
            .collect();
        by_lang.sort_by_key(|t| (t.forced, !t.default, t.id));
        if let Some(t) = by_lang.first() {
            return Some(Some(t.id));
        }
    }
    None
}

/// Most pixels libmpv draws in software for one frame; a larger screen scales the rest.
const MAX_RENDER: (u32, u32) = (2560, 1440);

/// The largest even frame size inside `max_w x max_h` with the shape of the video. A video smaller
/// than that is scaled up by mpv and not by the window: the subtitles are part of the frame, and
/// so stay as sharp as the screen.
pub fn fit_frame_size(video_w: u32, video_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let max_w = max_w.clamp(64, MAX_RENDER.0);
    let max_h = max_h.clamp(64, MAX_RENDER.1);
    if video_w == 0 || video_h == 0 {
        return (even(max_w), even(max_h));
    }
    let scale = (max_w as f64 / video_w as f64).min(max_h as f64 / video_h as f64);
    let w = ((video_w as f64 * scale).round() as u32).clamp(64, max_w);
    let h = ((video_h as f64 * scale).round() as u32).clamp(64, max_h);
    (even(w), even(h))
}

fn even(n: u32) -> u32 {
    (n & !1).max(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: i64, kind: TrackKind, lang: Option<&str>, title: Option<&str>) -> Track {
        Track {
            id,
            kind,
            title: title.map(str::to_owned),
            lang: lang.map(str::to_owned),
            codec: None,
            selected: false,
            default: false,
            forced: false,
            external: false,
        }
    }

    #[test]
    fn track_labels_avoid_repeating_language() {
        let t1 = track(1, TrackKind::Sub, Some("eng"), Some("English (Full ASS)"));
        assert_eq!(t1.display_label(), "English (Full ASS)");
        let t2 = track(2, TrackKind::Sub, Some("eng"), Some("Signs & Songs"));
        assert_eq!(t2.display_label(), "English · Signs & Songs");
        let t3 = track(3, TrackKind::Audio, Some("jpn"), None);
        assert_eq!(t3.display_label(), "Japanese");
        let t4 = track(4, TrackKind::Sub, None, None);
        assert_eq!(t4.display_label(), "Track 4");
    }

    #[test]
    fn pick_track_matches_off_title_and_normalized_lang() {
        let tracks = vec![
            track(1, TrackKind::Audio, Some("jpn"), Some("Original")),
            track(2, TrackKind::Audio, Some("eng"), Some("Dub")),
            track(1, TrackKind::Sub, Some("eng"), Some("Signs & Songs")),
            track(2, TrackKind::Sub, Some("en"), Some("Full Subtitles")),
        ];
        assert_eq!(
            pick_track(&tracks, TrackKind::Sub, &TrackPreference::off()),
            Some(None)
        );
        assert_eq!(
            pick_track(&tracks, TrackKind::Audio, &TrackPreference::off()),
            None
        );
        let pref = TrackPreference {
            lang: Some("eng".into()),
            title: Some("Full Subtitles".into()),
            disabled: false,
        };
        assert_eq!(pick_track(&tracks, TrackKind::Sub, &pref), Some(Some(2)));

        let lang_only = TrackPreference {
            lang: Some("ja".into()),
            title: None,
            disabled: false,
        };
        assert_eq!(
            pick_track(&tracks, TrackKind::Audio, &lang_only),
            Some(Some(1))
        );
    }

    #[test]
    fn fit_frame_size_keeps_aspect_and_fills_the_screen() {
        assert_eq!(fit_frame_size(1920, 1080, 1280, 720), (1280, 720));
        assert_eq!(fit_frame_size(1920, 1080, 1320, 880), (1320, 742));
        // 480p: the frame, and with it the subtitles, is as large as the screen.
        assert_eq!(fit_frame_size(854, 480, 1920, 1080), (1920, 1078));
        assert_eq!(fit_frame_size(640, 480, 1920, 1080), (1440, 1080));
        assert_eq!(fit_frame_size(1920, 1080, 3840, 2160), (2560, 1440));
        assert_eq!(fit_frame_size(1920, 1080, 900, 600), (900, 506));
    }
}
