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
    let loads = async_channel::unbounded().1;
    let watcher = tokio::spawn(seiton_player::mpv::watch(config_rx, loads, tx));

    let mut seen = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while let Ok(Ok(ev)) = tokio::time::timeout_at(deadline, rx.recv()).await {
        let done = matches!(ev, PlayerEvent::Stopped { .. } | PlayerEvent::Disconnected);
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

/// #431: another file, and then the same one again, in the mpv that is open, paused and started
/// with a position of its own.
#[tokio::test(flavor = "current_thread")]
#[ignore = "needs mpv on PATH"]
async fn opens_files_in_the_running_mpv() {
    let name = format!("seiton-test-load-{}", std::process::id());
    let source = |rate: u32| format!("av://lavfi:testsrc=duration=60:rate={rate}");
    let mut child = tokio::process::Command::new("mpv")
        .args([
            "--no-config",
            "--no-terminal",
            "--vo=null",
            "--ao=null",
            "--pause",
            "--start=50",
            &format!("--input-ipc-server={}", ipc_path(&name)),
            &source(10),
        ])
        .kill_on_drop(true)
        .spawn()
        .expect("mpv on PATH");
    let (tx, rx) = async_channel::unbounded();
    let poll = Duration::from_millis(200);
    let (_config, config_rx) =
        tokio::sync::watch::channel(seiton_player::WatchConfig { name, poll });
    let (load_tx, loads) = async_channel::unbounded();
    let watcher = tokio::spawn(seiton_player::mpv::watch(config_rx, loads, tx));

    let next = async |wanted: &dyn Fn(&PlayerEvent) -> bool| {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let ev = rx.recv().await.unwrap();
                if wanted(&ev) {
                    return ev;
                }
            }
        })
        .await
        .expect("the event in time")
    };
    next(&|e| matches!(e, PlayerEvent::MediaChanged { .. })).await;
    for (rate, start) in [(12, 0.0), (12, 20.0)] {
        let (done, taken) = tokio::sync::oneshot::channel();
        let path = source(rate);
        let load = seiton_player::Load { path, start, done };
        load_tx
            .send(seiton_player::PlayerCommand::Load(load))
            .await
            .unwrap();
        assert_eq!(taken.await, Ok(true));
        next(
            &|e| matches!(e, PlayerEvent::MediaChanged { path: Some(p), .. } if *p == source(rate)),
        )
        .await;
        let at = next(&|e| matches!(e, PlayerEvent::Position { .. })).await;
        let PlayerEvent::Position { time_pos, .. } = at else {
            unreachable!()
        };
        assert!((time_pos - start).abs() < 5.0, "{time_pos} for {start}");
        // It plays on.
        next(&|e| matches!(e, PlayerEvent::Position { time_pos: t, .. } if *t > time_pos + 0.5))
            .await;
    }
    watcher.abort();
    let _ = child.kill().await;
}

#[test]
#[ignore = "needs mpv on PATH"]
fn mpv_saves_a_thumbnail() {
    let dir = tempfile::tempdir().unwrap();
    let file = std::path::Path::new("av://lavfi:testsrc=duration=10:rate=10:size=1280x720");
    let out = seiton_player::thumbnail::make(None, file, dir.path()).expect("a frame");
    assert!(std::fs::metadata(out).unwrap().len() > 1000);
}
