//! Talks to a real mpv (needs `mpv` on PATH): `cargo test -p seiton-player -- --ignored`.

use std::time::Duration;

use seiton_player::{PlayerEvent, ipc_path};

#[tokio::test(flavor = "current_thread")]
#[ignore = "needs mpv on PATH"]
async fn follows_a_real_mpv() {
    let name = format!("seiton-test-{}", std::process::id());
    let mut child = tokio::process::Command::new("mpv")
        .args([
            "--no-config",
            "--no-terminal",
            "--vo=null",
            "--ao=null",
            &format!("--input-ipc-server={}", ipc_path(&name)),
            "av://lavfi:testsrc=duration=4:rate=10",
        ])
        .kill_on_drop(true)
        .spawn()
        .expect("mpv on PATH");
    let (tx, rx) = async_channel::unbounded();
    let (_config, config_rx) = tokio::sync::watch::channel(seiton_player::WatchConfig {
        name,
        poll: Duration::from_millis(200),
    });
    let watcher = tokio::spawn(seiton_player::mpv::watch(config_rx, tx));

    let mut seen = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while let Ok(Ok(ev)) = tokio::time::timeout_at(deadline, rx.recv()).await {
        let done = matches!(ev, PlayerEvent::Stopped | PlayerEvent::Disconnected);
        seen.push(ev);
        if done {
            break;
        }
    }
    watcher.abort();
    let _ = child.kill().await;

    assert!(seen.contains(&PlayerEvent::Connected), "{seen:?}");
    assert!(
        seen.iter().any(|e| matches!(e, PlayerEvent::MediaChanged { path: Some(p), .. } if p.contains("testsrc"))),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|e| matches!(e, PlayerEvent::Position { duration, .. } if *duration > 3.0)),
        "{seen:?}"
    );
}

#[test]
#[ignore = "needs mpv on PATH"]
fn mpv_saves_a_thumbnail() {
    let dir = tempfile::tempdir().unwrap();
    let file = std::path::Path::new("av://lavfi:testsrc=duration=10:rate=10:size=1280x720");
    let out = seiton_player::thumbnail::make(None, file, dir.path()).expect("a frame");
    assert!(std::fs::metadata(out).unwrap().len() > 1000);
}
