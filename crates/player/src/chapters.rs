//! Chapter classification for Skip Opening / Skip Ending (#416).
//!
//! Pure logic over [`Chapter`] lists from libmpv. Skipping an ending jumps to the start of the
//! next chapter when one exists so post-credits scenes are never skipped past.

use crate::libmpv::Chapter;

/// Which skippable segment playback is currently inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipKind {
    Opening,
    Ending,
}

impl SkipKind {
    pub const fn button_label(self) -> &'static str {
        match self {
            Self::Opening => "Skip opening",
            Self::Ending => "Skip ending",
        }
    }
}

/// An active skippable chapter and the timestamp to seek to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkipSegment {
    pub kind: SkipKind,
    pub start: f64,
    pub end: f64,
}

/// Classify a chapter title as an opening or ending sequence, if recognizable (#416).
pub fn classify_chapter(title: &str) -> Option<SkipKind> {
    let raw = title.trim();
    if raw.is_empty() {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    // Never classify post-credits / preview / recap chapters as ending.
    if lower.contains("post-credit")
        || lower.contains("post credit")
        || lower.contains("after credit")
        || lower.contains("preview")
        || lower.contains("epilogue")
        || lower.contains("recap")
        || lower.contains("prologue")
    {
        return None;
    }

    // Split on non-alphanumeric separators to inspect clean words.
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return None;
    }

    let is_op_token = |w: &str| {
        matches!(w, "op" | "opening" | "intro")
            || w.strip_prefix("op")
                .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()))
    };
    let is_ed_token = |w: &str| {
        matches!(w, "ed" | "ending" | "outro" | "credits" | "credit")
            || w.strip_prefix("ed")
                .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()))
    };

    if words.iter().any(|&w| is_op_token(w)) {
        Some(SkipKind::Opening)
    } else if words.iter().any(|&w| is_ed_token(w)) {
        Some(SkipKind::Ending)
    } else {
        None
    }
}

/// Return the active skippable segment at `pos` seconds, or `None` when outside usable chapters.
///
/// When a chapter follows the ending (e.g. a post-credits scene or next-episode preview), `end`
/// is that next chapter's start time rather than the end of the file (#416).
pub fn active_skip(chapters: &[Chapter], pos: f64, duration: f64) -> Option<SkipSegment> {
    if chapters.is_empty() || !pos.is_finite() || !duration.is_finite() || duration <= 0.0 {
        return None;
    }
    let idx = chapters.iter().rposition(|c| c.time <= pos + 0.05)?;
    let ch = &chapters[idx];
    let kind = classify_chapter(&ch.title)?;
    let start = ch.time.max(0.0);
    let end = chapters
        .get(idx + 1)
        .map(|next| next.time.min(duration))
        .unwrap_or(duration);
    if end - start < 1.5 || pos >= end - 0.5 {
        return None;
    }
    Some(SkipSegment { kind, start, end })
}

/// How far a skip goes in a file without chapters: an opening is almost always 90 s, and this
/// ends just before the episode goes on.
pub const SKIP_AHEAD_SECS: f64 = 85.0;
/// Openings start before this.
const OPENING_BEFORE_SECS: f64 = 5.0 * 60.0;
/// Shorter episodes have no opening of 90 s.
const FULL_EPISODE_SECS: f64 = 15.0 * 60.0;

/// Where a skip of [`SKIP_AHEAD_SECS`] goes, early in an episode without any chapters: nothing
/// tells where its opening is.
pub fn skip_ahead(chapters: &[Chapter], pos: f64, duration: f64) -> Option<f64> {
    let early = (0.0..OPENING_BEFORE_SECS).contains(&pos);
    (chapters.is_empty() && early && duration >= FULL_EPISODE_SECS).then_some(pos + SKIP_AHEAD_SECS)
}

/// Start timestamp (seconds) of a real Ending chapter, if the file has one (#414).
///
/// Unlike [`next_episode_prompt_at`], returns `None` for files without a usable ending chapter so
/// chapterless files never shrink or interrupt playback mid-story.
pub fn ending_chapter_start(chapters: &[Chapter], duration: f64) -> Option<f64> {
    if !duration.is_finite() || duration <= 2.0 {
        return None;
    }
    let ed = chapters
        .iter()
        .rev()
        .find(|c| classify_chapter(&c.title) == Some(SkipKind::Ending))?;
    let start = ed.time.clamp(0.0, duration);
    (duration - start >= 1.5).then_some(start)
}

/// Timestamp (seconds) when the "Next episode" card should appear (#414):
/// - At the start of the Ending chapter when the file has one, OR
/// - Near the end (last 8%, clamped to 15..=90 s; or 85% for short clips) when the file has no
///   usable ending chapter.
pub fn next_episode_prompt_at(chapters: &[Chapter], duration: f64) -> Option<f64> {
    if let Some(start) = ending_chapter_start(chapters, duration) {
        return Some(start);
    }
    if !duration.is_finite() || duration <= 2.0 {
        return None;
    }
    let tail = if duration < 20.0 {
        (duration * 0.15).max(1.5)
    } else {
        (duration * 0.08).clamp(15.0, 90.0)
    };
    Some((duration - tail).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(title: &str, time: f64) -> Chapter {
        Chapter {
            title: title.into(),
            time,
        }
    }

    #[test]
    fn classifies_common_opening_and_ending_names() {
        for s in [
            "OP",
            "OP1",
            "Opening",
            "Opening Theme",
            "Intro",
            "01. Opening",
        ] {
            assert_eq!(classify_chapter(s), Some(SkipKind::Opening), "{s}");
        }
        for s in ["ED", "ED 1", "Ending", "Ending Credits", "Credits", "Outro"] {
            assert_eq!(classify_chapter(s), Some(SkipKind::Ending), "{s}");
        }
        for s in [
            "",
            "Prologue",
            "Part A",
            "Part B",
            "Post-Credits Scene",
            "Next Episode Preview",
            "Epilogue",
            "Recap",
            "Chapter 01",
        ] {
            assert_eq!(classify_chapter(s), None, "{s}");
        }
    }

    #[test]
    fn skipping_ending_stops_at_post_credits_scene() {
        let chapters = vec![
            ch("Prologue", 0.0),
            ch("OP", 60.0),
            ch("Part A", 150.0),
            ch("Part B", 720.0),
            ch("ED", 1290.0),
            ch("Post-Credits", 1380.0),
        ];
        assert_eq!(active_skip(&chapters, 30.0, 1440.0), None);
        assert_eq!(
            active_skip(&chapters, 75.0, 1440.0),
            Some(SkipSegment {
                kind: SkipKind::Opening,
                start: 60.0,
                end: 150.0,
            })
        );
        assert_eq!(
            active_skip(&chapters, 1300.0, 1440.0),
            Some(SkipSegment {
                kind: SkipKind::Ending,
                start: 1290.0,
                end: 1380.0,
            })
        );
        // Inside the post-credits scene itself: no skip button.
        assert_eq!(active_skip(&chapters, 1390.0, 1440.0), None);
        assert_eq!(next_episode_prompt_at(&chapters, 1440.0), Some(1290.0));
        // Without chapters, triggers ~90s before the end of a 24-minute episode.
        assert_eq!(next_episode_prompt_at(&[], 1440.0), Some(1350.0));
        // Short clip fallback.
        assert_eq!(next_episode_prompt_at(&[], 12.0), Some(10.2));
    }

    #[test]
    fn no_button_without_usable_chapters() {
        assert_eq!(active_skip(&[], 10.0, 1440.0), None);
        let plain = vec![ch("Chapter 1", 0.0), ch("Chapter 2", 600.0)];
        assert_eq!(active_skip(&plain, 100.0, 1440.0), None);
        // Chapters without an opening: there is none.
        assert_eq!(skip_ahead(&plain, 100.0, 1440.0), None);
    }

    #[test]
    fn without_chapters_it_skips_the_length_of_an_opening() {
        assert_eq!(skip_ahead(&[], 100.0, 1440.0), Some(185.0));
        assert_eq!(skip_ahead(&[], 299.0, 1440.0), Some(384.0));
        assert_eq!(skip_ahead(&[], 300.0, 1440.0), None);
        // A short, and a length that is not known yet.
        assert_eq!(skip_ahead(&[], 100.0, 300.0), None);
        assert_eq!(skip_ahead(&[], 0.0, f64::NAN), None);
    }
}
