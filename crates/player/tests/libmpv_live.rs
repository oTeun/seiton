//! Live test driving the built-in libmpv engine against a real video file (#406).
//! Ignored by default because CI runners may not ship `libmpv` yet.

use std::time::{Duration, Instant};

use seiton_player::{EmbeddedCommand, EmbeddedEvent, EmbeddedPlayer, PlayerEvent, TrackKind};

#[test]
#[ignore]
fn libmpv_decodes_frames_tracks_and_chapters() {
    let path =
        std::env::var("SEITON_TEST_VIDEO").expect("set SEITON_TEST_VIDEO to a local video file");
    let (major, minor) = EmbeddedPlayer::check_available().expect("libmpv available");
    eprintln!("libmpv client API {major}.{minor}");

    let (player, rx) = EmbeddedPlayer::start().expect("start libmpv");
    let handle = player.handle();
    handle.send(EmbeddedCommand::SetRenderSize {
        width: 1280,
        height: 720,
    });
    handle.send(EmbeddedCommand::Load {
        path,
        start: 1.0,
        sub_pref: None,
        audio_pref: None,
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut saw_connected = false;
    let mut saw_media = false;
    let mut saw_position = false;
    let mut tracks = Vec::new();
    let mut chapters = Vec::new();
    let mut frames = 0u64;

    while Instant::now() < deadline {
        if let Ok(ev) = rx.try_recv() {
            match ev {
                EmbeddedEvent::Player(PlayerEvent::Connected) => saw_connected = true,
                EmbeddedEvent::Player(PlayerEvent::MediaChanged { .. }) => saw_media = true,
                EmbeddedEvent::Player(PlayerEvent::Position { time_pos, duration }) => {
                    if duration > 0.0 && time_pos >= 0.0 {
                        saw_position = true;
                    }
                }
                EmbeddedEvent::TracksChanged(t) => tracks = t,
                EmbeddedEvent::ChaptersChanged(c) => chapters = c,
                EmbeddedEvent::FrameReady(seq) => frames = seq,
                EmbeddedEvent::Error(e) => panic!("libmpv error: {e}"),
                _ => {}
            }
            if saw_connected && saw_media && saw_position && frames >= 3 && !tracks.is_empty() {
                break;
            }
        } else {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    assert!(saw_connected, "expected Connected");
    assert!(saw_media, "expected MediaChanged");
    assert!(saw_position, "expected Position");
    assert!(frames >= 1, "expected at least one decoded frame");
    assert!(
        tracks.iter().any(|t| t.kind == TrackKind::Audio),
        "expected audio tracks: {tracks:?}"
    );
    assert!(
        tracks.iter().any(|t| t.kind == TrackKind::Sub),
        "expected subtitle tracks: {tracks:?}"
    );
    assert!(!chapters.is_empty(), "expected chapters");

    let frame = handle.latest_frame().expect("latest frame stored");
    assert_eq!(frame.width, 1280);
    assert_eq!(frame.height, 720);
    assert_eq!(frame.bytes.len(), (frame.width * frame.height * 4) as usize);
    let non_zero = frame.bytes.iter().filter(|&&b| b != 0).count();
    assert!(non_zero > 1000, "rendered frame should not be blank");

    handle.send(EmbeddedCommand::Quit);
}

/// mpv does not report an unchanged property again, so the next episode, as long as the one
/// before, came without a duration: no seek bar and never marked watched.
#[test]
#[ignore]
fn next_file_of_the_same_length_reports_its_position() {
    let path =
        std::env::var("SEITON_TEST_VIDEO").expect("set SEITON_TEST_VIDEO to a local video file");
    let next = std::env::temp_dir().join(format!("seiton-next-{}.mkv", std::process::id()));
    std::fs::copy(&path, &next).expect("copy the video");
    let next = next.to_string_lossy().into_owned();

    let (player, rx) = EmbeddedPlayer::start().expect("start libmpv");
    let handle = player.handle();
    let plays = |path: &str| {
        handle.send(EmbeddedCommand::Load {
            path: path.into(),
            start: 0.0,
            sub_pref: None,
            audio_pref: None,
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut opened = false;
        while Instant::now() < deadline {
            match rx.try_recv() {
                Ok(EmbeddedEvent::Player(PlayerEvent::MediaChanged { path: Some(p), .. })) => {
                    opened = p == path;
                }
                Ok(EmbeddedEvent::Player(PlayerEvent::Position { .. })) if opened => return true,
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        false
    };
    let (first, second) = (plays(&path), plays(&next));
    handle.send(EmbeddedCommand::Quit);
    let _ = std::fs::remove_file(&next);
    assert!(first, "expected a position in the first file");
    assert!(second, "expected a position in the next file");
}
