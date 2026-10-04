//! Service tests against scripted HTTP and launcher fakes on tokio's paused clock.

use super::*;
use crate::model::ItemState;
use crate::net::fake::{FakeHttp, FakeLauncher, resp};
use seiton_core::{Anime, AnimeId, ListEntry, ListStatus, MediaFormat, Titles};

const NYAA: &str = include_str!("../tests/fixtures/nyaa.xml");
const TORRENT: &str = "d4:infod6:lengthi10e4:name5:a.mkvee";

fn store() -> Store {
    let store = Store::open_in_memory().unwrap();
    let a = Anime {
        id: AnimeId(154587),
        titles: Titles {
            romaji: "Sousou no Frieren".into(),
            ..Default::default()
        },
        episodes: Some(28),
        format: Some(MediaFormat::Tv),
        status: Some(AiringStatus::Finished),
        start_date: FuzzyDate::new(2023, 9, 29),
        ..Default::default()
    };
    store.upsert_anime(&a, 0).unwrap();
    let mut e = ListEntry::new(AnimeId(154587));
    e.status = ListStatus::Current;
    e.progress = 11;
    store.replace_list_from_server(&[e]).unwrap();
    store
}

fn http() -> Arc<FakeHttp> {
    Arc::new(FakeHttp::with(Box::new(|req: &HttpRequest| {
        if req.url.contains("download/1234567.torrent") {
            Some(resp(
                200,
                &[("Content-Type", "application/x-bittorrent")],
                TORRENT,
            ))
        } else if req.url.contains("nyaa.si") {
            Some(resp(200, &[("ETag", "e1")], NYAA))
        } else {
            None
        }
    })))
}

fn service(
    store: Store,
    http: Arc<FakeHttp>,
    launcher: Arc<FakeLauncher>,
    dir: &std::path::Path,
) -> (TorrentService, async_channel::Receiver<TorrentEvent>) {
    TorrentService::new(
        store,
        http,
        Arc::new(FakeHttp::default()),
        launcher,
        Arc::new(TokioClock::new(1_711_800_000)),
        ServiceConfig {
            data_dir: dir.to_path_buf(),
            ..Default::default()
        },
    )
    .unwrap()
}

fn drain(rx: &async_channel::Receiver<TorrentEvent>) -> Vec<TorrentEvent> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

#[tokio::test(start_paused = true)]
async fn check_notify_download() {
    let dir = tempfile::tempdir().unwrap();
    let launcher = Arc::new(FakeLauncher::default());
    let (svc, rx) = service(store(), http(), launcher.clone(), dir.path());
    // The external-application path (qBittorrent is the default, #35).
    let mut s = svc.settings();
    s.download.client = crate::settings::ClientKind::External;
    svc.set_settings(s);
    drain(&rx);
    svc.startup();
    svc.check_feed(false).await;
    let feed = svc.feed();
    assert_eq!(feed.items.len(), 1);
    let it = &feed.items[0];
    assert_eq!(it.media_id, Some(AnimeId(154587)));
    assert_eq!(it.state, ItemState::Selected);
    let events = drain(&rx);
    assert!(
        events.iter().any(
            |e| matches!(e, TorrentEvent::Notify(n) if n.body.contains("Sousou no Frieren #12"))
        ),
        "{events:?}"
    );
    // Second automatic check: no repeated notification (D-14).
    svc.check_feed(false).await;
    assert!(
        !drain(&rx)
            .iter()
            .any(|e| matches!(e, TorrentEvent::Notify(_)))
    );

    svc.download_marked();
    svc.process_downloads().await;
    let d = &svc.downloads()[0];
    assert_eq!(d.state, DownloadState::HandedOff, "{:?}", d.last_error);
    let calls = launcher.calls.lock().unwrap().clone();
    assert_eq!(calls[0].0, "open");
    assert!(calls[0].1[0].ends_with(".torrent"));
    assert_eq!(svc.archive().len(), 1);
    svc.reexamine();
    assert_eq!(svc.feed().items[0].state, ItemState::DiscardedNormal);
}

#[tokio::test(start_paused = true)]
async fn offline_keeps_cache() {
    let dir = tempfile::tempdir().unwrap();
    let st = store();
    let (svc, _rx) = service(
        st.clone(),
        http(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    svc.startup();
    svc.check_feed(true).await;
    let (svc, rx) = service(
        st,
        Arc::new(FakeHttp::default()),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    svc.check_feed(true).await;
    let feed = svc.feed();
    assert_eq!(feed.items.len(), 1);
    assert!(feed.from_cache && feed.error.is_some());
    assert!(
        drain(&rx)
            .iter()
            .any(|e| matches!(e, TorrentEvent::CheckFinished { ok: false, .. }))
    );
}

#[tokio::test(start_paused = true)]
async fn autodl_run_and_simulation() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx) = service(
        store(),
        http(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    let mut s = svc.settings();
    s.autodl.enabled = true;
    svc.set_settings(s);
    let dest = dir.path().join("Frieren");
    let id = svc
        .save_rule(AutoDlRule {
            enabled: true,
            media_id: AnimeId(154587),
            destination: dest.clone(),
            comparison_title: "Sousou no Frieren".into(),
            ..Default::default()
        })
        .unwrap();
    let sim = svc.simulate(id).await;
    assert_eq!(sim.len(), 1);
    assert_eq!(sim[0].episode, 12);
    assert!(svc.autodl_items().is_empty());
    let (summary, _) = svc.autodl_run(false, None).await;
    assert_eq!(summary.downloaded, 1);
    let items = svc.autodl_items();
    assert_eq!(items.len(), 1);
    assert!(items[0].downloaded);
    let d = svc.downloads();
    assert_eq!(d[0].origin, DownloadOrigin::Rule);
    assert_eq!(d[0].destination.as_deref(), Some(dest.as_path()));
    // Already handled: a second run adds nothing.
    let (summary, _) = svc.autodl_run(false, None).await;
    assert_eq!(summary.downloaded, 0);
    assert!(
        svc.save_rule(AutoDlRule {
            media_id: AnimeId(1),
            destination: "relative".into(),
            ..Default::default()
        })
        .is_err()
    );
}

#[tokio::test(start_paused = true)]
async fn quick_filters_and_marks() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, _rx) = service(
        store(),
        http(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    svc.startup();
    svc.check_feed(true).await;
    let key = svc.feed().items[0].item.key.clone();
    svc.mark(std::slice::from_ref(&key), false);
    assert_eq!(svc.feed().items[0].state, ItemState::DiscardedNormal);
    svc.select_fansub(&key);
    assert_eq!(svc.fansub_groups(AnimeId(154587)), ["Erai-raws"]);
    svc.discard_all_for_anime(&key);
    assert!(
        svc.filters()
            .iter()
            .any(|f| f.name == "Discard \"Sousou no Frieren\"")
    );
    assert!(!svc.explain(&key).is_empty());
}

#[tokio::test(start_paused = true)]
async fn run_loop_shuts_down() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, rx) = service(
        store(),
        http(),
        Arc::new(FakeLauncher::default()),
        dir.path(),
    );
    let runner = svc.clone();
    let h = tokio::spawn(async move { runner.run().await });
    // Startup schedules the overdue feed check 15 s later.
    tokio::time::sleep(Duration::from_secs(20)).await;
    svc.shutdown();
    h.await.unwrap();
    assert!(
        drain(&rx)
            .iter()
            .any(|e| matches!(e, TorrentEvent::CheckFinished { ok: true, .. }))
    );
}
