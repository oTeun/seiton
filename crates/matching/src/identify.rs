//! Now-playing recognition (MATCH-12, DET-05/06): identify what mpv is playing without a prior
//! library scan by running the parser, matcher and hydrator on the path (or `media-title`).

use crate::hydrator::{EpisodeData, Hydration, Hydrator};
use crate::local_file::{FileKind, LocalFile, separate_file_path};
use crate::matcher::{MatchOutcome, Matcher, MediaContainer};
use seiton_core::AnimeId;

/// Video file extensions (Seanime `util/fs.go`), lowercase without the dot.
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "avi", "mkv", "mov", "flv", "wmv", "webm", "mpeg", "mpg", "m4v", "3gp", "3g2", "ogg",
    "ogv", "vob", "mts", "m2ts", "ts", "f4v", "ogm", "rm", "rmvb", "drc", "yuv", "asf", "amv",
    "m2v", "mpe", "mpv", "mp2", "svi", "mxf", "roq", "nsv", "f4p", "f4a", "f4b",
];

/// Whether a file name has a video extension (case-insensitive).
pub fn is_video_file(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| VIDEO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// Why playing media was not identified.
#[derive(Clone, Debug, PartialEq)]
pub enum NotIdentified {
    /// Neither a path nor a title was given.
    Empty,
    /// Not a video file (audio, image, stream URL...).
    NotVideo,
    /// Opening/ending/trailer: never counts as an episode.
    NotAnEpisode,
    /// The matcher found no media above the threshold.
    NoMatch(MatchOutcome),
}

/// A recognized episode.
#[derive(Clone, Debug, PartialEq)]
pub struct Identified {
    pub media_id: AnimeId,
    /// Episode relative to `media_id` (after absolute-number normalization).
    pub episode: i32,
    pub kind: FileKind,
    pub hydration: Hydration,
    pub score: f64,
    /// The parsed file (release group, episode title... for display).
    pub file: LocalFile,
}

/// Identify what is playing.
///
/// `path` is mpv's `path` property (a full file path); `media_title` its `media-title`,
/// used when the path is missing or not a file. Files inside a library folder use the folders
/// below the root as extra titles; other files use only their parent folder, so that
/// "Downloads" or a drive letter is never taken for a title.
pub fn identify<S: AsRef<str>>(
    path: Option<&str>,
    media_title: Option<&str>,
    library_roots: &[S],
    container: &MediaContainer,
    data: &dyn EpisodeData,
) -> Result<Identified, NotIdentified> {
    let path = path.map(str::trim).filter(|p| !p.is_empty() && !is_url(p));
    let mut lf = match (path, media_title.map(str::trim).filter(|t| !t.is_empty())) {
        (Some(p), _) => {
            let lf = playing_file(p, library_roots);
            if !is_video_file(&lf.name) {
                return Err(NotIdentified::NotVideo);
            }
            lf
        }
        (None, Some(t)) => LocalFile::from_parts(t, t, &[] as &[&str]),
        (None, None) => return Err(NotIdentified::Empty),
    };
    if lf.is_probably_nc() {
        return Err(NotIdentified::NotAnEpisode);
    }

    let outcome = Matcher::new(container).match_file(&lf);
    let Some(id) = outcome.media_id else {
        return Err(NotIdentified::NoMatch(outcome));
    };
    lf.media_id = Some(id);
    let hydration = Hydrator::new(container, data).hydrate_file(&mut lf);
    let media_id = lf.media_id.unwrap_or(id);
    Ok(Identified {
        media_id,
        episode: lf.metadata.episode,
        kind: lf.metadata.kind.unwrap_or(FileKind::Main),
        hydration,
        score: outcome.score,
        file: lf,
    })
}

/// The playing file parsed: the folders below a library root are extra titles, elsewhere only
/// the parent folder is.
fn playing_file<S: AsRef<str>>(path: &str, library_roots: &[S]) -> LocalFile {
    let sp = separate_file_path(path, library_roots);
    let dirs = match sp.root {
        Some(_) => &sp.dirnames[..],
        None => &sp.dirnames[sp.dirnames.len().saturating_sub(1)..],
    };
    LocalFile::from_parts(path, &sp.filename, dirs)
}

/// A playing file the user matched by hand or locked in the library (MATCH-11/16, #241): main
/// episode `episode` of `media_id`, whatever the matcher would say. The name is still parsed
/// for what is shown. A batch file ("01-02") stored as its last episode holds the whole range,
/// as when it is recognized (MATCH-10).
pub fn identify_pinned<S: AsRef<str>>(
    path: &str,
    library_roots: &[S],
    media_id: AnimeId,
    episode: u32,
) -> Identified {
    let mut file = playing_file(path, library_roots);
    let episode = episode as i32;
    file.media_id = Some(media_id);
    file.metadata.episode = episode;
    file.metadata.kind = Some(FileKind::Main);
    let batch = file
        .parsed
        .episode_range
        .last()
        .and_then(|n| crate::text::string_to_int(n))
        .is_some_and(|last| i64::from(last) == i64::from(episode));
    Identified {
        media_id,
        episode,
        kind: FileKind::Main,
        hydration: if batch {
            Hydration::Main
        } else {
            Hydration::Skipped
        },
        // The user's word beats any score.
        score: f64::INFINITY,
        file,
    }
}

fn is_url(s: &str) -> bool {
    s.split_once("://").is_some_and(|(scheme, _)| {
        scheme.len() > 1 && scheme.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hydrator::NoEpisodeData;
    use crate::media::MatchMedia;
    use seiton_core::MediaFormat;

    fn container() -> MediaContainer {
        MediaContainer::new([MatchMedia {
            id: AnimeId(154587),
            romaji: "Sousou no Frieren".into(),
            english: "Frieren: Beyond Journey's End".into(),
            episodes: Some(28),
            format: Some(MediaFormat::Tv),
            start_year: 2023,
            ..Default::default()
        }])
    }

    #[test]
    fn identifies_outside_library() {
        let r = identify(
            Some("D:\\Downloads\\[SubsPlease] Sousou no Frieren - 14 (1080p) [6EB72DA5].mkv"),
            None,
            &["E:/Anime"],
            &container(),
            &NoEpisodeData,
        )
        .unwrap();
        assert_eq!((r.media_id, r.episode), (AnimeId(154587), 14));
        assert_eq!(r.file.parsed_folders.len(), 1);
    }

    #[test]
    fn media_title_fallback() {
        let r = identify(
            Some("https://example.org/stream"),
            Some("Frieren Beyond Journey's End - 03"),
            &[] as &[&str],
            &container(),
            &NoEpisodeData,
        )
        .unwrap();
        assert_eq!(r.episode, 3);
    }

    #[test]
    fn rejections() {
        let c = container();
        let id = |p: &str| identify(Some(p), None, &["E:/Anime"], &c, &NoEpisodeData);
        assert_eq!(
            id("E:/Anime/Frieren/OST 01.flac"),
            Err(NotIdentified::NotVideo)
        );
        assert_eq!(
            id("E:/Anime/Frieren/Sousou no Frieren - NCOP.mkv"),
            Err(NotIdentified::NotAnEpisode)
        );
        assert!(matches!(
            id("E:/Anime/Other/Completely Different Show - 01.mkv"),
            Err(NotIdentified::NoMatch(_))
        ));
        assert_eq!(
            identify(None, None, &["E:/Anime"], &c, &NoEpisodeData),
            Err(NotIdentified::Empty)
        );
    }

    /// #241: a file matched by hand is what the user said, even when the matcher would place it
    /// nowhere; a batch file keeps its range only when the stored episode is its last.
    #[test]
    fn pinned_match_skips_the_matcher() {
        let path = "E:/Anime/Other/[Group] Completely Different Show - 01.mkv";
        assert!(matches!(
            identify(
                Some(path),
                None,
                &["E:/Anime"],
                &container(),
                &NoEpisodeData
            ),
            Err(NotIdentified::NoMatch(_))
        ));
        let r = identify_pinned(path, &["E:/Anime"], AnimeId(154587), 5);
        assert_eq!(
            (r.media_id, r.episode, r.kind, r.hydration),
            (AnimeId(154587), 5, FileKind::Main, Hydration::Skipped)
        );
        assert_eq!(r.file.name, "[Group] Completely Different Show - 01.mkv");

        let batch = "E:/Anime/[Group] Completely Different Show - 01-02.mkv";
        let hydration =
            |episode| identify_pinned(batch, &["E:/Anime"], AnimeId(1), episode).hydration;
        assert_eq!(hydration(2), Hydration::Main);
        assert_eq!(hydration(7), Hydration::Skipped);
    }

    #[test]
    fn video_extensions() {
        assert!(is_video_file("a.MKV"));
        assert!(!is_video_file("a.mp3"));
        assert!(!is_video_file("noext"));
    }
}
